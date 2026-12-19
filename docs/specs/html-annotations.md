# 设计规格：HTML 预览与 HTML 附件标注（HTML Preview & Attachment Annotations）

> 状态：**已定稿（2026-12-08，完成全部设计决策对齐，正式在 `feat/html-annotations` Dev Worktree 实施 P1–P4）**
> 覆盖表面：**桌面端（Mac / Windows）+ iOS 端**全表面支持：
> 1. AI 显式 `.html` / `.htm` 附件（Rendered 渲染态 DOM/区域/文字标注 + Source 源码态行号附注）
> 2. 消息内联 ```` ```html preview ````（及手动展开的 ```` ```html ````）预览块
> 3. 历史记录只读回放（Desktop 历史窗口 + iOS 会话历史查看器）
>
> 关联既有：
> - 附件与图片标注规格：[`docs/specs/attachment-annotations.md`](./attachment-annotations.md)
> - 桌面沙箱：`src/lib/htmlSandbox.ts`、`src/components/HtmlSandboxFrame.vue`、`src-tauri/src/html_sandbox.rs`
> - 桌面预览与内联：`src/views/popup/AttachmentPreviewPanel.vue`、`src/components/MarkdownContent.vue`
> - iOS 沙箱与内联：`ios/AskHuman/Views/Markdown/WideBlockViewer.swift`（`SandboxedHtmlWebView`）、`ios/AskHuman/Views/Attachments/AssetViews.swift`、`ios/AskHuman/Views/Markdown/WebPage.swift`、`ios/AskHuman/Resources/WebMarkdown/render.js`
> - 后端汇总与协议：`src-tauri/src/annotations.rs`、`src-tauri/src/ios/wire.rs`、`ios/Packages/AskHumanKit/Sources/AHProtocol/Messages.swift`

---

## 1. 背景与高星开源基准调研

AskHuman 已支持离线沙箱渲染 `.html` / `.htm` 附件与消息内联 ```` ```html preview ```` 块，同时已上线 Markdown / 代码 / Diff / 图片的附件与回复图标注（`v0.20.0`）。当 Agent 交付交互式 HTML 原型、数据看板、排版方案或 UI Demo 时，用户当前只能切回 HTML 源码按行批注，无法像评审真实页面一样直接在渲染态点选按钮、框选局部布局或划选文案。

本规格拒绝拍脑袋造轮子，直接基于 GitHub 上高星、经过大量 AI Coding 工作流实战验证的开源库协议与源码进行收敛设计：

| 开源项目 | GitHub Stars | 协议 | 参考的核心源码与设计 | AskHuman 采纳部分 |
| --- | --- | --- | --- | --- |
| **`aidenybai/react-grab`** | ★ 7,760 | MIT | `packages/react-grab/src/core/html-preview.ts`（`getInlineHTMLPreview`） | 单行净化 HTML 片段摘要：剥离冗长内联样式与框架噪点属性，优先保留 `id`、`role`、`aria-label`、`data-testid`、精简 `class`、`href`、`type`、`name` 与截断文本 |
| **`stagewise-io/stagewise`** | ★ 6,836 | AGPL-3.0 | 浏览器原型评审中的 Browse / Annotate 隔离思想 | 浏览态与标注态彻底隔离，不破坏原型自身的按钮点击、Tab 切换、表单交互与滚动 |
| **`benjitaylor/agentation`** | ★ 5,626 | Polyform Shield（仅参考开放协议格式） | `annotation.v1.1.json`、`generate-output.ts`（Standard 协议）、`element-identification.ts`（≤4 层语义路径 + Shadow DOM 穿透）、`page-toolbar-css/index.tsx`（区域框选语义叶子剪枝 + 父包含去重 + 5 元素上限） | 协议骨架（语义元素名 + `Location` 路径 + `Position` 坐标 + `Viewport`）、区域框选防爆炸算法与三合一交互模型 |
| **W3C Web Annotation / `hypothesis/client` & `alienzhou/web-highlighter`** | `h` ★ 3.2k / `web-highlighter` ★ 991 | BSD-2 / MIT | W3C `TextQuoteSelector`（`exact` + `prefix` + `suffix`）与非破坏性高亮（`CSS.highlights` / 范围锚定） | 划文字消歧上下文（`prefix` + `exact` + `suffix`）与不改写作者 DOM 结构的高亮回显 |

---

## 2. 已确认设计决策表

| 编号 | 决策项 | 结论 | 状态 |
| --- | --- | --- | --- |
| H1 | 输出协议骨架 | 采用 **Agentation `Standard` 协议** 为主干，融合 **React Grab 单行净化 HTML 片段**（`getInlineHTMLPreview`），嵌套进 AskHuman 现有 `[user_annotations]` 的 `# <target>` 分组中；不默认塞入冗长 `computedStyles`，保持 Agent 上下文清爽 | 已定 |
| H2 | 三合一交互原语 | **① 选元素（Element）**（悬停高亮/点击抓取元素路径 + 净化 HTML 片段 + 坐标）、**② 框选区域（Area）**（拖拽虚线框覆盖空白间距/多组件/SVG/Canvas，输出坐标 + 公共容器 + 剪枝后的覆盖元素列表）、**③ 划文字（Text）**（W3C `TextQuoteSelector`：`exact` + `prefix` + `suffix` + 最近元素路径）；本期不做多选累加（Cmd+Click）与动画冻结 | 已定 |
| H3 | 覆盖表面与平台 | **桌面端 + iOS 端全覆盖**：`.html`/`.htm` 附件（Rendered 渲染态 + Source 源码态）、消息内联 ```` ```html preview ````（含手动展开的 ```` ```html ````）块、以及历史记录只读回放 | 已定 |
| H4 | 区域框选输出形式 | **纯结构化 DOM + 坐标 + 覆盖元素列表**，不额外截屏烘焙 PNG（零额外视觉 Token 消耗，且桌面 sandbox iframe 与 iOS `WKWebView` 表现 100% 一致） | 已定 |
| H5 | 工具栏模式与排序 | **显式四段工具栏**，默认「浏览」不干扰原型交互；排序 **`[ 浏览 \| 选元素 \| 框选区域 \| 划文字 ]`**（详见 §2.1 调研依据与防爆炸机制） | 已定 |
| H6 | 禁止选字页面兜底 | 内置**三层防阻断机制**：① 仅在「划文字」态临时注入高优先级 `user-select: text !important`（切回浏览即撤销）；② 利用早于作者脚本执行的 `<head>` 沙箱闭包在 capture 阶段屏蔽作者 `selectstart`/`copy` 阻断；③ `<canvas>`/图片/图标/`<button>` 等物理不可选文本元素可无感回落到「选元素」或「框选区域」 | 已定 |
| H7 | 编号与空批注规则 | 每个 HTML 目标内独立从 **①②③…** 连续递增编号（删除自动重排，对齐图片标注 A13）；**选元素 / 框选区域允许留空批注**（纯标号，方便回复框写「把 ① 的风格改成 ② 那样」），**划文字要求必填批注**（对齐现有文档附注） | 已定 |
| H8 | 沙箱安全边界 | **零降级**：桌面端严格保留 `<iframe sandbox="allow-scripts" referrerpolicy="no-referrer">`（绝不放开 `allow-same-origin`）与离线 CSP；iOS 端保持非持久化匿名源 `WKWebView`；所有标注气泡编辑器由**宿主（Vue / SwiftUI）原生渲染在沙箱外**，作者脚本无法篡改或窃取用户输入 | 已定 |
| H9 | 配额与汇总管理 | 复用既有全局配额（单目标上限 **50 条**，单次请求总计上限 **300 条**，单条 `note` 上限 **2000 字符**）；统一汇入底部「附注」抽屉，点击条目自动跳转并滚到对应元素/区域/高亮处闪动提示；仅含 HTML 标注也可直接提交 | 已定 |
| H10 | iOS 线协议与兼容 | 新增增量能力位 `Caps::html_annotations`（老 Mac 不下发，iOS 自动隐藏 HTML 标注入口避免静默丢弃）；线协议全程**零 Mac 本地磁盘路径**（`.html` 附件走 `assetId`，内联块走 `blockIndex`）；SQLite 无需升级 `SCHEMA_VERSION` | 已定 |
| H11 | 浏览时直接选字 | 桌面弹窗和 iOS 的内联网页、展开预览和 HTML 附件都能选字添加附注。点击入口才编辑。内联网页把选区带到现有侧栏或全屏。保留专用「划文字」行为。 | 2026-12-14 用户确认 |
| H12 | 桌面网页选字的浮动按钮 | 「添加附注」沿用正文按钮的不透明底色、圆角和悬停样式，颜色跟随弹窗主题。网页本身可以使用另一套配色。 | 2026-12-14 用户确认 |
| H13 | 网页的默认文字色与深浅外观 | 附件 HTML 和手动展开的 ```` ```html ```` 卡片按页面原样显示，像浏览器标签页。应用不替页面决定文字色、链接色和底色，也不声明 `color-scheme`：页面没设的，文字是浏览器默认的黑色，底是白纸，不随窗口深浅变化。页面自己写了 `color-scheme` 或 `prefers-color-scheme` 的，仍跟随窗口外观。主题变量（`--ah-*`、`--background`、`--foreground` 等）照常提供。消息里的自动无痕预览（```` ```html preview ````）不变，仍沿用消息的字体和颜色、透明底。桌面和 iOS 一致（详见 §7.5）。 | 2026-12-16 用户确认 |
| H14 | agent 怎么写 HTML 预览；自动预览展开后的外观 | 写法不放进全局提示词（MCP 工具描述、`--agent-help` 正文、托管规则），也不拆成多篇：只有一篇按需说明，入口只有 CLI 的 `AskHuman help html`（只打印文字，不开窗口）；MCP 不设自己的入口，工具描述里那句指针让 agent 在 shell 里运行同一条命令。常驻文字里原来关于 html 的一句，换成指向它的短句（保留触发词 `html preview`），不写细节。说明讲三种显示方式、主题变量、不要写死配色、限制。同时，自动预览展开后（桌面侧栏、iOS 全屏）沿用它在消息里的外观，不再是白纸；附件和手动展开的卡片仍按页面原样（H13）。桌面和 iOS 一致（详见 §7.6）。 | 2026-12-16 已实现，待用户复核（用户原话：「这种细节加在全局提示词不合适」「是不是可以按 3 怎么抽一下」「你需要拆这么细吗」；对最初的 MCP `help` 参数：「这是 MCP 加帮助信息的最佳实践吗」，随后「都走 cli 不行吗」） |

### 2.1 工具栏排序调研与「框选多元素」防爆炸机制

针对「其他主流工具如何排序」以及「框选是否容易框进过多元素、表达麻烦」的顾虑，调研结论如下：

1. **主流工具排序规律**：
   - **纯图片/截图标注工具**（CleanShot X、macOS 预览、AskHuman 图片标注）：画面无 DOM 结构，只能靠视觉框定，因此「框选」排在标注第一位。
   - **DOM 检查 / AI 网页标注工具**（Chrome DevTools Inspect、`react-grab` ★7.8k、`stagewise` ★6.8k、`agentation` ★5.6k）：**「选元素」占实际使用频次的 60–70%**（点一下即可 100% 精准锁单个按钮/卡片/标题，免去手稳拉框与误框邻居），**「框选区域」占 ~20–25%**（圈选多组件组合、空白间距、SVG/Canvas），**「划文字」占 ~10–15%**（修改具体文案或错别字）。
   - **综合推荐排序**：**`[ 浏览 | 选元素 | 框选区域 | 划文字 ]`**（桌面快捷键 `V` / `E` / `B` / `T`）。既保留 DOM 评审中最高频的「选元素」作为第一标注动作，又把最符合视觉直觉的「框选区域」紧邻放在第二位（高于「划文字」）。
2. **「框选区域」防多元素爆炸机制（直接吸收 Agentation 源码并增强）**：
   - **噪点过滤**：剔除尺寸超过视口 `80% × 50%` 的外层大容器（避免整个 `<main>` / `<body>` 混入）与 `< 10×10px` 的装饰微粒。
   - **语义叶子收集**：优先命中语义元素（`button, a, input, select, textarea, img, svg, canvas, p, h1..h6, li, label, td, th`），对 `div/span` 仅在其包含直接文本或可交互属性且内部不再嵌套上述语义元素时收录。
   - **父包含去重（Ancestor Deduplication）**：若候选集里元素 A 包含元素 B（`A.contains(B)`），剔除冗余父元素 A，只保留最具体的语义叶子。
   - **最近公共容器提炼（AskHuman 增强）**：自动计算所有命中叶子的最近公共语义祖先（如 `section.pricing-grid`），作为 `Container` 单行上下文——即使框进整片卡片区，Agent 一眼就能知道属于哪个布局块。
   - **严格上限截断（Cap = 5）**：文本输出最多列举前 **5 个**最具代表性的元素（按视觉阅读顺序 top→bottom, left→right 排序），超出部分折叠为 `+N more`。
   - **空区域退化**：若框内无语义元素（如两张卡片间的留白、Canvas 图表局部、SVG 路径区域），优雅退化为 `Empty area` + 精确矩形坐标 + 最近外层参考容器，绝不报错、绝不输出垃圾 DOM。

---

## 3. 沙箱架构与安全模型

### 3.1 零降级隔离原则

桌面端现有 `src/lib/htmlSandbox.ts` + `src-tauri/src/html_sandbox.rs` 与 iOS 端 `SandboxedHtmlWebView` 的安全契约**一条都不放松**：

- **桌面端**：继续使用 `<iframe sandbox="allow-scripts" referrerpolicy="no-referrer">`（无 `allow-same-origin`、`allow-top-navigation`、`allow-popups`、`allow-forms`、`allow-modals`），继续使用离线 CSP（`default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; img-src data:; font-src data:; connect-src 'none'; ...`）。
- **iOS 端**：
  - `.html` 附件与全屏内联 HTML（`WideBlockViewer`）：继续使用 `.nonPersistent()` `WKWebView` + 离线 CSP + `baseURL: nil`（opaque origin）。
  - 消息流内联 ```` ```html preview ```` 块：内联页面保持紧凑只读浏览（无痕呈现，页面里不画工具栏），页面上方一行安静的页眉里有「标注」图标按钮与紫色数量角标（`N`），点击即以「元素」模式直接打开全屏 `WideBlockViewer`（全功能四段 Liquid Glass 工具栏 + 键盘上方悬浮 Liquid Glass 输入卡），退出后角标立即同步回消息流（避免在嵌套 `WKWebView` + `iframe` 里与外层消息滚动手势打架）。手动展开的普通 ```` ```html ```` 块仍是带框卡片，顶栏保留原先的按钮，页面按原样显示（H13）。
- **标注编辑器在宿主渲染（Host-Rendered Editor）**：输入批注的浮窗（桌面端 macOS 毛玻璃气泡 / iOS 端键盘上方悬浮 Monochrome Liquid Glass 输入卡）**严格渲染在沙箱外部的宿主视图树中**。沙箱内只上报高亮锚点矩形与文档坐标，由宿主计算避让摆放或平滑滚动避让并承载输入框。作者 HTML 的 CSS/JS 永远看不到、也无法伪造批注输入框。

### 3.2 抗作者脚本篡改的注入层

标注运行时脚本（`htmlAnnotatorScript`）与现有 `bridgeScript` 一并注入在 `<head>` 最前端（先于任何作者 `<style>` / `<script>` 执行），采取以下加固措施：

1. **闭包快照原生 API**：在作者脚本运行前，于 IIFE 私有闭包中捕获 `window.parent.postMessage`（iOS 为 `window.webkit.messageHandlers.ahHtmlAnnotate.postMessage`）、`Element.prototype.attachShadow`、`document.elementsFromPoint`、`window.getSelection`、`Range`、`NodeFilter`、`TreeWalker`、`DOMRect`、`MutationObserver` 等引用，防止作者脚本 monkey-patch 破坏桥接或伪造消息。
2. **每渲染随机 `nonce` 鉴权**：沿用现有 `createSandboxNonce()`，宿主只接收携带精确 `nonce` 且 `event.source === iframe.contentWindow` 的消息；沙箱内也只处理宿主发来且携带同一 `nonce` 的控制指令（`set-tool` / `sync-annotations` / `focus-annotation` / `clear-draft` / `set-theme`）。
3. **Closed ShadowRoot 视觉覆盖层**：所有悬停框、区域虚线框、元素高亮边框、①②③ 编号徽章均挂载在附加于 `document.documentElement` 下的一个 `<ah-annotator-root>` 的 **closed ShadowRoot**（`mode: "closed"`）内，使用基于 `overlayHost` 文档原点的 `position: absolute; top: 0; left: 0; pointer-events: none; z-index: 2147483647;`（仅徽章本身 `pointer-events: auto`），确保在桌面与 iOS `WKWebView` 滚动时 1:1 锁死跟随不漂移：
   - 作者页面的 `* { margin: 0; all: unset; }` 无法污染覆盖层样式；
   - 作者脚本执行 `document.body.innerHTML = ...` 不会抹掉覆盖层；
   - 覆盖层宿主带私有 WeakSet/Symbol 标记，在 `elementsFromPoint`、区域框选和 `TreeWalker` 中被无条件排除。

### 3.3 「禁止选字页面」三层兜底实现细节（H6）

许多 UI 原型、仪表盘、Tailwind `select-none` 页面或交互 Demo 会禁止文字选中。沙箱脚本按如下三层机制精确解决，且严格限制在「划文字」态生效：

```text
工具切换为 "browse"（默认）
  └─ 移除 html[data-ah-tool]，撤销所有样式覆盖与事件拦截 → 页面 100% 原生交互

工具切换为 "text"（划文字）
  ├─ [第 1 层 · CSS 强解锁]
  │   注入在 <head> 的受保护样式表（MutationObserver 防止被作者移除）激活：
  │   html[data-ah-tool="text"],
  │   html[data-ah-tool="text"] *,
  │   html[data-ah-tool="text"] *::before,
  │   html[data-ah-tool="text"] *::after {
  │     user-select: text !important;
  │     -webkit-user-select: text !important;
  │     -webkit-touch-callout: default !important;
  │   }
  │   同时放开阻挡选字的覆盖层 pointer-events（仅针对带文本节点的非透明元素，不破坏页面布局）。
  │
  ├─ [第 2 层 · Capture 阶段抢占拦截]
  │   在 document 捕获阶段（注册早于作者脚本）：
  │   - `selectstart` / `copy`：调用 `event.stopImmediatePropagation()`（不 preventDefault），
  │     让浏览器照常完成文本选区，同时阻止作者的 `onselectstart="return false"` 或事件监听器取消选区；
  │   - `click`：调用 `event.preventDefault()` + `event.stopImmediatePropagation()`，
  │     防止在 `<a>` / `<button>` 上拖选或松手时误触发页面跳转/弹窗/状态切换；
  │   - `mousedown` / `pointerdown`：若作者监听阻止默认行为导致无法起选，在捕获阶段隔离作者监听器。
  │
  └─ [第 3 层 · 物理不可选元素回落]
      1) WebKit/iOS 中 `<button>` 内部文字即便设了 `user-select: text` 仍可能拒绝拖拽拉选：
         在「划文字」态下，若用户点击了一个包含可见纯文本但无法拉出 Range 的 `<button>`/`<a>`/`<label>`，
         自动弹出轻量快捷提示「标注此元素文案」或「切换为选元素」，一键直接选中该元素完整文本创建标注。
      2) 对 `<canvas>` / 位图 `<img>` / 无 `<text>` 的矢量 `<svg>`：
         点击时在顶部工具条浮现 1 行轻提示「此区域不含可选文本，可用『选元素』或『框选区域』标注」，
         用户一键切换即可，永不卡死。
```

### 3.4 沙箱 ↔ 宿主双向消息协议

所有消息均为纯 JSON 对象，强制校验 `nonce` 与字段边界：

#### Host → Sandbox（通过 `iframe.contentWindow.postMessage` / iOS `evaluateJavaScript`）
| `type` | 载荷 | 说明 |
| --- | --- | --- |
| `ah-html-set-tool` | `{ nonce, tool: "browse" \| "element" \| "area" \| "text", readonly: boolean }` | 切换当前工具模式；只读历史态下锁定为 `readonly: true`（仅允许点击徽章查看，不可新建） |
| `ah-html-sync-annotations` | `{ nonce, entries: SandboxRenderEntry[], activeId?: string, draft?: SandboxDraftHighlight }` | 同步当前目标下的已存标注（用于绘制 ①②③ 徽章、框选虚线、文本高亮）及正在编辑的草稿态高亮 |
| `ah-html-capture-selection` | `{ nonce }` | 用户点「添加附注」后，向当前网页读取选中的文字和上下文 |
| `ah-html-open-selection` | `{ nonce, pick }` | 展开内联网页后在新视口重定位文字，交给原有文字附注编辑器 |
| `ah-html-focus-annotation` | `{ nonce, id: string }` | 从底部「附注」抽屉点击某条标注时，滚动到该锚点并播放 1.2s 脉冲高亮，同时回传当前最新视口坐标供宿主弹出气泡 |
| `ah-html-set-theme` | `{ nonce, theme: "light" \| "dark" }` | 动态切换主题变量（无需重载 iframe 丢状态） |
| `ah-html-find` | `{ nonce, seq, query, caseSensitive, navigate, current }` | 重新搜索并高亮；回传命中总数，把第 `current` 个设为当前命中（`current < 0`：全部画出、没有当前命中），`navigate` 为真时滚动到它（详见 §3.5） |
| `ah-html-find-go` | `{ nonce, seq, delta }` | 在命中之间前进 / 后退（首尾循环）并滚动到新的当前命中；还没有当前命中时，前进从第一个、后退从最后一个开始 |
| `ah-html-find-select` | `{ nonce, seq, index, navigate }` | 把上一次搜索的第 `index` 个命中设为当前（`index < 0`：取消当前，其余照画），`navigate` 为真时滚动到它；用于由宿主决定「哪一个是当前」的场合（§3.5 内联卡片） |
| `ah-html-find-clear` | `{ nonce }` | 清除全部高亮与命中状态 |

#### Sandbox → Host（通过 `window.parent.postMessage` / iOS `WKScriptMessageHandler`）
| `type` | 载荷 | 说明 |
| --- | --- | --- |
| `ah-html-ready` | `{ nonce, viewport: { width, height }, scrollHeight }` | 沙箱初始化完成，宿主收到后下发当前 `tool` 与 `entries` |
| `ah-html-height` | `{ nonce, height }` | 既有内联高度同步（不变） |
| `ah-html-open-link` | `{ nonce, href }` | 既有可信外链点击（仅 `tool === "browse"` 时触发） |
| `ah-html-pick-element` | `{ nonce, label, selector, htmlSnippet, bbox, anchorRect, viewport }` | 「选元素」命中一个元素，宿主打开新建气泡 |
| `ah-html-pick-area` | `{ nonce, bbox, container?, elements, totalElements, anchorRect, viewport }` | 「框选区域」松手完成，宿主打开新建气泡 |
| `ah-html-selection-state` | `{ nonce, hasSelection, anchorRect? }` | 选区是否有效。桌面另外提供定位浮动按钮的矩形 |
| `ah-html-pick-text` | `{ nonce, quote, prefix?, suffix?, label, selector, bbox, anchorRect, viewport }` | 选用附注入口或使用专用「划文字」工具后，宿主打开编辑器 |
| `ah-html-badge-click` | `{ nonce, id, anchorRect }` | 用户点击已有 ①②③ 徽章或文字高亮，宿主在 `anchorRect` 旁打开编辑/只读气泡 |
| `ah-html-scroll` | `{ nonce, scrollX, scrollY, activeAnchorRect? }` | 沙箱内滚动时节流通知宿主更新打开中的气泡位置（或滚出视口时自动收起） |
| `ah-html-hint` | `{ nonce, code: "non_selectable_canvas" \| "button_text_fallback", fallbackPayload? }` | 物理不可选元素轻提示 |
| `ah-html-find-ready` | `{ nonce }` | 查找运行时就绪（文档每次加载发一次）；宿主据此发出排队中的查找请求，或重放上一次搜索（§3.5） |
| `ah-html-find-result` | `{ nonce, seq, total, current, rect? }` | 对 `ah-html-find` / `ah-html-find-go` / `ah-html-find-select` 的应答，`seq` 原样回传；`total` 为 0 时 `current` 必为 -1，`total` > 0 时 `current` 为 -1 表示没有当前命中。`rect`（`{ top, left, width, height }`，相对 iframe 视口）只在该命令把当前命中带入视野之后附上，是当前命中第一个客户端矩形，宿主用它换算命中在屏幕上的位置 |
| `ah-html-find-selection` | `{ nonce, text }` | 文档内划选文字变化（120 ms 防抖，≤ 200 字符），宿主据此给 ⌘F 预填 |
| `ah-html-find-key` | `{ nonce, key: "f" \| "g" \| "Escape", metaKey, ctrlKey, shiftKey, altKey }` | 焦点在 iframe 内时按下的查找快捷键（主修饰键 + F / G，以及 Esc）：键盘事件不会冒泡到宿主文档，只能由沙箱移交 |

> **坐标系约定**：
> - `bbox`（持久化 & 发给 Agent）：**文档绝对 CSS 像素坐标**（`x = rect.left + scrollX`, `y = rect.top + scrollY`, `w = rect.width`, `h = rect.height`，取整，防滚动漂移；同时记录创建时的 `viewport: { width, height }`）。
> - `anchorRect`（仅实时气泡定位用，不持久化）：**相对于 iframe / WebView 视口的 CSS 像素坐标**（`left, top, width, height`），宿主加上 iframe 自身 `getBoundingClientRect()` 偏移即可把气泡精准贴放在标注外侧。

### 3.5 内容查找（⌘F）

**范围**：桌面的两个窗口（Popup 与历史窗口）、两处：附件预览面板里渲染态的 `.html` 附件与展开的 ```` ```html preview ```` 块（附件范围的查找）；消息流里的内联 ```` ```html preview ```` 卡片，以及点「预览」就地展开的 ```` ```html ```` 块（问题区范围的查找，见下文「内联卡片」与「历史窗口」）。内联卡片只在 `MarkdownContent` 自己或它所在的块带 `data-find-seg`（页面把这段文字交给自己的查找）时才注入查找运行时，其余场合的文档不带它。iOS 见本节末尾的「iOS」。

**为什么搜索必须在沙箱里做**：沙箱是不带 `allow-same-origin` 的 opaque origin，宿主读不到 iframe 的 DOM；在 iframe 里敲的键也不会到达宿主文档。因此搜索、高亮与滚动都由随沙箱注入的 `src/lib/htmlFindScript.js` 完成（`<script data-ah-sandbox-find>`，位于 bridge / annotator 之后、作者脚本之前，原生 API 在闭包里先行快照），宿主只通过上表的消息收发查询、命中数与快捷键。

- **文本模型**：每个块级元素的文本是一段 run，命中可以跨行内元素（`<b>fo</b>o`），但不会跨块边界、`<br>` 或替换元素；任意空白（查询与正文，`<pre>` 也一样）都读作一个空格，所以短语不受源码换行与缩进影响；大小写折叠不改变下标（整串小写，含大写西格玛 / 带点大写 I 的文本回退逐字符）；上限 50000 个命中。run 按文本节点分段存放，只记下被折叠掉的空白的位置，不为每个字符存数组，所以 9 MB 的日志一次查询约 0.1 s（逐字符存数组时约 0.6 s，每敲一个字都要付一次）。
- **不搜索**：`display: none` / `visibility: hidden` 的文字、`script` / `style` / `noscript` / `template`、表单控件与媒体元素内部、闭合 `<details>` 里除首个 `<summary>` 之外的内容、Shadow DOM 与嵌套 iframe 里的内容。是否闭合 `<details>` 用 DOM 判断而不是版面：各引擎对被跳过内容的盒子报告并不一致。
- **绘制**：用 CSS Custom Highlight API（`::highlight(ah-find)` / `::highlight(ah-find-current)`，颜色与宿主自己的查找高亮一致，随主题切换）。不支持它的引擎（Safari 17.2 之前的 WebKit，WKWebView 用的是系统自带的那一份）退化为只画当前命中：半透明方框画在 closed ShadowRoot 里，按滚动容器裁剪，在 `scroll`（捕获）与 `resize` 时由 `requestAnimationFrame` 重绘。
- **滚动**：当前命中沿其所在的每一层滚动容器由内向外居中（边距 48 px），最后滚动页面本身；已经舒适地在可视范围内时不动。
- **事件驱动**：宿主在收到 `ah-html-find-ready` 之前不发请求，同一时刻只保留一个在途请求，被更新请求取代的请求以 `null` 结算；文档重载（例如切换主题）后用 `ready` 触发一次静默重放，恢复高亮与当前命中。没有轮询，也没有延迟重试；唯一的定时器是划选上报的 120 ms 防抖。
- **等待时不出声**（查找栏的通用规则，PDF 预览与内联卡片同样适用）：还没有答案时，查找栏不加任何状态文字（不显示「搜索中」），也不先标一个「无匹配」：状态行是占满整行的一行，它每出现 / 消失一次，下面的内容就跟着跳一下，每按一个键跳一次。附件范围在文档第一次回答之前把计数留空（`AttachmentFindState.pending`），回答之后每次按键都保留上一次的计数，直到新的答案到达；问题区在没有任何命中而卡片还在计数时同样留空。PDF（系统预览）的「加载中 / 搜索中」同样不上报：首次回答前留空，之后保留上一次的答案，搜索进行时上 / 下一个暂不响应（它会改写正要走的命中）；「无可搜索文字 / 不支持 / 超限 / 出错」是这份文件的属性，跨按键保持原样，不先消失再出现。状态行只留给这类不会随按键变化的情形（文件还在加载、不可读、不支持等）。
- **快捷键**：沙箱在 `window` 的捕获阶段监听 `keydown`，把主修饰键 + F / G（含 ⇧）与 Esc 以 `ah-html-find-key` 交给宿主。主修饰键与宿主一致（macOS 为 ⌘，其余平台为 Ctrl，由宿主在生成引导脚本时传入），另一个修饰键留给页面自己（macOS 上 Ctrl+F 是文本框里的光标绑定）；F / G 会 `preventDefault`，Esc 不会；转发前先把尚在防抖中的划选上报出去，保证宿主读到的是按键那一刻的选区。宿主（`AttachmentPreviewPanel.onHtmlFindKey`）用与自身键盘一致的规则处理：F 打开附件范围的查找栏并以划选文字预填，G / ⇧G 跳转，Esc 仅在附件查找激活时关闭它。
- **安全**：消息沿用每渲染随机 `nonce`；宿主逐字段校验（整数、`total ≤ 1_000_000`、`current ∈ [-1, total-1]`、`rect` 各值有限且 |v| ≤ 1e6（不合格只丢掉矩形、保留命中数）、按键白名单）。与标注一样，恶意作者脚本可以从宿主发来的消息里读到 `nonce`，但伪造这些消息最多只能打开 / 关闭查找栏、篡改命中数、让问题区滚到别处，或给输入框预填一段 ≤ 200 字符的文字。
- **内联卡片（问题区范围）**：宿主读不到卡片文档，所以卡片「自己搜自己」，宿主的会话（`useFindSession`）把它当作一个异步回答的单元并入自己的命中序列。
  - **登记**：`MarkdownContent` 自己或它的某个祖先带 `data-find-seg`（`closest`）时给卡片文档注入查找运行时，并经 `inlineHtmlFind.ts` 把卡片登记为 DOM 查找的「帧」（`findInDom.setFindFrame`）；只有运行时已就绪（`ah-html-find-ready`，宿主随即 `announceUpdate` 让打开着的查找把它算进来）且卡片正显示预览（没切到源码）时才参与。切到源码时参与查找的是源码文字，切回预览后卡片的命中数无需重算。
  - **阅读顺序**：卡片在所在段落文本里的偏移与文本命中的偏移比大小，卡片的全部命中排在这个位置上（同一位置卡片在前），`n/total` 是合并后的序号与总数。
  - **异步，不等人**：计数请求是 `ah-html-find` + `current = -1`（全部命中画出、没有当前命中、不滚动），卡片答完才并入；文本命中从不等卡片，没回答的卡片只是暂时不计入。没有任何命中而卡片还在计数时，查找栏既不显示数量，也不标「无匹配」，更不添任何提示文字（见上文「等待时不出声」）。卡片的答案只改变命中的编号：用户正在看的命中不会被挪走，也不会因此再滚动一次；只有一次搜索原本无处可落（文本里没有命中）时，第一个到达的卡片命中才成为落点。宿主对一张卡片同一时刻只留一个在途请求（新请求取代旧请求），所以正在计数的卡片不会被发别的命令；落点发出的「选中」请求在发出时就记为已显示，被动重绘不会再补发一个（否则它会取代落点的请求，让滚动落空）。
  - **当前命中**：导航到卡片里的命中时，先让其他卡片取消当前（`ah-html-find-select`，`index = -1`），再让目标卡片 `select(index, navigate: true)`；卡片自己把命中带入卡片视口并回传 `rect`，宿主用卡片的 `getBoundingClientRect()` 加上 `rect` 算出命中在屏幕上的位置，把问题区滚到使它居中（边距 48 px，已舒适可见则不动）；没有 `rect` 时退而对准整张卡片。被动重绘（Markdown 更新、卡片就绪）从不滚动。
  - **快捷键**：卡片里按主修饰键 + F / G（⇧）与 Esc 经 `ah-html-find-key` 交给 `MarkdownContent`，它在根上派发冒泡的 `find-frame-key`（带卡片内的划选文字），`PopupRegions.onFindFrameKey` 在窗口不接受输入（`nativePreviewBlocked`）时丢弃，否则交给 `useFindSession.handleFrameKey`：F 打开问题区查找并以划选文字预填，G / ⇧G 跳转，Esc 仅在问题区查找激活时关闭它。
  - **历史窗口**：同一套会话（`useFindSession`）直接用在所选记录上（`useHistoryFind`），问题区查找栏放在记录列上方（`.detail-find`，`FindBar` 以「在这条记录中查找 / 本条记录」命名），附件范围的查找栏仍在预览面板里，二者共用一个会话，⌘F 去往最后一次操作所在的区域（点击 / 滚轮 / Tab 进入记录或预览面板；原生预览里的点击由 `interaction` 键上报）。记录里被搜索的文字不由数据重建，而是读 `HistoryDetail` 里带 `data-find-seg` 的块（正文 `message`、附件名 `files`、提问块 `q-<i>`、留言的结果 `note`、批注 `annotations` / `draft-annotations`），按阅读顺序；窗口自己的字（「问题 1/2」「回复」「推荐」「附件（n）」「批注」、文件大小、勾号与文件图标、批注序号）用 `data-find-skip` 排除，所以找的永远是记录里写下的内容。块里的内联 HTML 卡片经 `find-frame-key` / `markdown-content-updated` 事件冒泡到记录窗格（`.detail-pane`），与 Popup 的处理一致。切换到另一条记录时，查找栏与查询保持，新记录从它的第一个命中开始；同一条记录重载只重画。原生预览（PDF / 系统预览）转发的 ⌘F / ⌘G / Esc 由 `useHistoryPreview` 交给同一个会话；Esc 先收起查找栏，再收起预览面板。删除确认弹层打开时不接收查找快捷键。
  - **边界**：宿主对单张卡片最多采纳 50 000 个命中；关闭查找、清空查询、窗口失活时对已画过的卡片发 `ah-html-find-clear`，改查询或切换 Aa 则让卡片重新计数；迟到的旧答案按查询 / 大小写 / 清除代次丢弃。卡片重新渲染（主题切换、内容更新）会产生新的 iframe，旧句柄随之作废、新卡片重新计数。
- **iOS**（`ios/AskHuman/Views/Find/`）：同一份运行时（`ios/AskHuman/Resources/WebMarkdown/htmlFindScript.js`，与本文件逐字节相同，由测试保证）也跑在手机上，但会话在原生一侧。
  - **会话与入口**：每个屏幕一个 `FindSession`（请求页、历史详情、附件预览、确认页），页面里各段可搜索的文字作为「参与者」登记，会话按它们在屏幕上的位置（`findPosition`）把命中并成一个序列，`n/total` 是合并后的序号与总数。入口是请求页「⋯」→「查找」、历史详情与附件预览右上角的放大镜、外接键盘的 ⌘F（⌘G / ⇧⌘G 跳转，按键交给最上层带查找的屏幕：附件查看器盖在页面上时是查看器的，下面的页面接不到（`FindScreens`）；Esc 关闭按标准做法接了两处——输入框的 `onKeyPress` 与屏幕的快捷键——但测试跑起来的 Esc 到不了应用，⌘F / ⌘G 能，所以 Esc 没有验证过）；查找栏在导航栏下方（iOS 26 起是 `safeAreaBar`，页面内容在栏下渐隐，之前是带材质的 inset），区分大小写在放大镜菜单里。与桌面一样，等待时不出声：没有「搜索中」，计数在原处变化。
  - **消息页（WKWebView）**：由页面控制器 `find.js`（`window.AHFind`）驱动共享运行时，并把页面里的内联 HTML 预览卡片并入同一序列，规则同上文「内联卡片」（卡片自己搜自己，序号按阅读顺序合并，卡片的答案从不挪走用户正在看的命中）；页面自己的界面（带 `data-find-skip` 的代码块工具条、图表与预览的状态行）不在搜索范围内。消息页与屏幕上的原生文字（问题、选项、回答、批注、附件名）各自是参与者，所以一次搜索横跨它们。
  - **消息页自己不滚**：它和文字一样高，躺在 App 的滚动视图里，所以引擎以 `hostScrolls` 创建：只移动页面里的滚动容器（代码块、宽表格），不再 `scrollBy` 页面本身（在 WKWebView 里那会把页面推进过度滚动区）；命中回传 `rect`，由 `FindScrolling` 把外层所有 `UIScrollView` 滚到命中处（边距 44，居于可视区约 35% 处，已舒适可见则不动，水平同理）。独立文档（文本 / HTML 附件）仍由引擎自己滚，滚动量被夹在文档的范围内（`withinPage`）。
  - **独立文档**：文本、Markdown 源码、HTML 源码（`SourceText`）与 HTML 预览（`AnnotatableHtmlWebView`）是各自的 WKWebView，查找运行时作为 user script 装在独立的 `WKContentWorld`（`askhuman-find`）里，文档自己的脚本够不着；两者的命中数与当前命中同样经 `find` 消息回传。HTML 预览在查找栏打开时让出键盘（平时为批注卡片留的「忽略键盘安全区」暂时取消），否则页尾的命中会被键盘盖住而无法滚上来。
  - **原生文字**：原生 Markdown（`-AHWebMarkdown NO`，以及问题 / 选项 / 回答等）按「叶子」搜索：每个 `Text` 叶子带一条路径，`AHMarkdown.FindMatcher` 在叶子文本上匹配（与引擎同一套规范：折叠空白、不区分大小写时逐字符小写、50000 条上限；代码块保留换行与缩进），命中用 `AttributedString` 的背景色画出（当前 `systemOrange`、其余 `systemYellow`），叶子背后的探针视图报告它在屏幕上的位置供滚动。diff 是惰性列表，按模型搜索（行文本），用 `ScrollViewReader` 滚到命中所在行。折叠的会话历史卡片只截取一部分内容，所以只有展开的卡片参与。
  - **PDF**：用 PDFKit 的 `PDFView` 自己显示（系统预览没有我们的查找），`beginFindString` 逐个回报命中，当前命中用选区高亮并 `go(to:)`；`PDFView` 在查找栏打开时同样让出键盘。
  - **当前命中的画法**：始终只用同一个 `Highlight` 对象承载当前命中并换其范围（`clear()` + `add()`）：换掉注册表里的对象，WebKit 会让上一个当前命中继续以当前色留在页面上。
  - **不搜索**：图片内容、各页顶部的元数据（时间、来源）与界面自己的字，以及 Mac 上同样不搜的部分（隐藏的文字、脚本与样式等）。

---

## 4. 元素定位、HTML 摘要与文本重锚定算法

### 4.1 元素名称与语义 CSS 路径（参照 Agentation `element-identification.ts`）

- **人类可读元素名（`label`，≤ 80 chars）**：
  - 交互元素优先取语义角色 + 可见文本/无障碍标签：如 `button "Start Free Trial"`、`a "Documentation"`、`input[type="email"] "Work email"`、`img "Architecture diagram"`、`svg (chart)`、`canvas (420×240)`。
  - 标题/段落取标签 + 截断首句（≤ 36 chars）：如 `h2 "Pricing Plans"`、`p "Choose a plan that scales…"`。
  - 通用容器取标签 + `#id` 或首语义类名：如 `section.pricing-grid`、`div#checkout-card`。
- **语义 CSS 路径（`selector`，≤ 256 chars，最多 4 层）**：
  1. 自目标向上遍历（穿透 open Shadow DOM 边界至 `host`），最多保留 4 层。
  2. 单层优先级：`#id`（非纯随机哈希时直接作为锚点终止上溯） > `[data-testid="..."]` / `[aria-label="..."]` > `tag.semantic-class`（自动过滤 Tailwind 原子类与构建哈希类如 `css-1a2b3c`、`svelte-xxx`，最多保留 2 个语义类） > `tag` + 必要时的 `:nth-of-type(k)`（仅在同父存在多个同类兄弟时补充）。
  3. 示例：`main > section.pricing-grid > div.card:nth-of-type(2) > button#pro-cta`。

### 4.2 单行净化 HTML 摘要（参照 React Grab `getInlineHTMLPreview`）

为帮助 Agent 在源码中秒级定位（尤其当页面是无语义类名、纯 Tailwind 或内联 `<style>` 原型时），对选中元素生成单行紧凑 HTML 片段（`htmlSnippet`，上限 **200 字符**）：

1. **优先保留属性（白名单排序）**：`id`、`data-testid`、`role`、`aria-label`、`name`、`type`、`href`（仅展示相对路径或截断 ≤40 字符）、`src`（`data:` URI 替换为 `data:...` 占位避免把 base64 倾倒给 Agent）、`class`（最多保留前 4 个类名，超长截断）、`placeholder`、`value`（password 类型屏蔽为 `***`）。
2. **强制剥离**：`style`（动辄数百字符内联样式）、`on*` 事件属性、`data-ah-*` 内部属性、超长 `data-*` 载荷。
3. **单行闭合格式**：
   - 叶子/短文本元素：`<button id="pro-cta" class="btn btn-primary">Start Free Trial</button>`
   - 容器元素（含子节点）：`<div class="card featured">…(3 children)</div>` 或首段可读文本截断至 ≤ 60 字符。
4. 对整个区域框选覆盖的每个元素，仅在列表内为前 5 个核心元素保留简版 `label` + `selector`（单行紧凑，不含冗余 HTML），保持输出克制。

### 4.3 W3C `TextQuoteSelector` 与重锚定（参照 Hypothesis / web-highlighter）

划文字标注记录：
- `quote`（`exact`）：选中文本折叠空白后的字符串（内部保留 ≤ 2000 字符，文本输出截断 ≤ 300 字符）。
- `prefix`：选区起点前最多 **32 字符**（来自同一块级容器或全页面文本流）。
- `suffix`：选区终点后最多 **32 字符**。
- `selector` & `label`：选区 `commonAncestorContainer` 最近元素节点（`Node.ELEMENT_NODE`）的语义路径与标签。

**重锚定与非破坏性渲染优先级**：
1. **文本高亮**：在沙箱内用 `TreeWalker(SHOW_TEXT)` 构造文档文本流，先在 `selector` 对应子树内按 `prefix + exact + suffix` 精确匹配；未命中则全文档按 `prefix + exact + suffix` 匹配；再未命中则回落到 `bbox` 虚线框。
   - **渲染方式**：优先使用现代浏览器原生的 **CSS Custom Highlight API**（`CSS.highlights.set("ah-html-text", new Highlight(...ranges))` + `::highlight(ah-html-text)`，桌面 WKWebView / Chromium / iOS 17.2+ Safari 原生支持），**完全不改写作者 DOM**（不会破坏作者的 `:nth-child`、React/Vue 节点引用或事件绑定）！
   - 仅当运行环境不支持 `CSS.highlights` 时，在 closed ShadowRoot 覆盖层根据 `range.getClientRects()` 绘制半透明高亮矩形（仍然**零修改作者 DOM**！）。
2. **元素重锚定（刷新/历史回放）**：优先 `document.querySelector(selector)` → 若页面有动态状态变化导致未命中，则按 `bbox` 文档坐标在覆盖层绘制虚线定位框并标注 `①` 徽章，保证历史回放 100% 不丢失视觉标记。
3. **区域重锚定**：直接按 `bbox` 文档绝对坐标绘制虚线框 + 左上角 `①` 徽章。

---

## 5. 统一数据模型与线协议

所有扩展严格遵循 **Additive & Backward-Compatible** 原则：既有正文附注、Markdown/代码/Diff 附注与图片标注的 JSON 形态**零破坏**。

### 5.1 Rust 核心模型（`src-tauri/src/annotations.rs`）

#### 1) 扩展 `AttachmentAnnotationTarget`
在既有 `Attachment` / `LinkedFile` / `ReplyImage` 之外，新增 **内联 HTML 预览块** 目标：

```rust
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum AttachmentAnnotationTarget {
    Attachment {
        index: Option<usize>,
        path: Option<String>,
        asset_id: Option<String>,
        name: Option<String>,
    },
    LinkedFile {
        path: String,
        name: Option<String>,
    },
    ReplyImage {
        question_index: usize,
        image_index: Option<usize>,
        image_id: Option<String>,
        upload_id: Option<String>,
        filename: Option<String>,
    },
    /// Inline ```html preview``` (or manually expanded ```html```) block in the request message.
    InlineHtml {
        /// 0-based index among all HTML fenced blocks in `request.message.text` (display as `#1`, `#2`…).
        #[serde(rename = "blockIndex")]
        block_index: usize,
        /// Optional human-readable label (e.g. `<title>` or first heading, sanitized).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
    },
}
```

> **为什么用 `blockIndex`（0-based HTML 围栏序号）？**
> 桌面端 `MarkdownContent.vue` 与 iOS 端 `render.js` 使用完全相同的 `markdown-it` 规则解析 ```` ```html ```` / ```` ```html preview ```` 围栏（均调用 `htmlFenceMode`），围栏出现顺序两端 100% 确定一致，且天然无需携带任何本地路径。

#### 2) 新增 HTML 标注结构与 `AttachmentAnnotationGroup::Html`

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HtmlRect {
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HtmlViewport {
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HtmlAreaElement {
    /// Human-readable element label (e.g. `button "Upgrade"`), max 80 chars.
    pub label: String,
    /// Semantic CSS path (<= 4 levels), max 256 chars.
    pub selector: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum HtmlAnnotationKind {
    /// Single DOM element picked via click/tap.
    Element {
        label: String,
        selector: String,
        /// React Grab-style single-line sanitized HTML snippet, max 200 chars.
        #[serde(default, skip_serializing_if = "Option::is_none", rename = "htmlSnippet")]
        html_snippet: Option<String>,
        bbox: HtmlRect,
    },
    /// Rectangular region dragged over spacing / multi-element / SVG / Canvas.
    Area {
        bbox: HtmlRect,
        /// Nearest common semantic ancestor of matched elements (or enclosing container for empty area).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        container: Option<String>,
        /// Pruned semantic leaf elements inside the area (max 5).
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        elements: Vec<HtmlAreaElement>,
        /// Total pruned semantic elements matched before the 5-item cap.
        #[serde(default, rename = "totalElements")]
        total_elements: u32,
    },
    /// Rendered text passage selected inside HTML (W3C TextQuoteSelector).
    Text {
        quote: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        prefix: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        suffix: Option<String>,
        label: String,
        selector: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        bbox: Option<HtmlRect>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HtmlAnnotationEntry {
    /// 1-based continuous number per HTML target (①②③…), renumbered on sanitize.
    pub number: u32,
    #[serde(flatten)]
    pub payload: HtmlAnnotationKind,
    /// Optional for `element` and `area` (H7); required non-empty for `text`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}
```

并在 `AttachmentAnnotationGroup` 中新增变体：

```rust
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum AttachmentAnnotationGroup {
    Text {
        target: AttachmentAnnotationTarget,
        entries: Vec<TextAttachmentEntry>,
    },
    Image { /* 既有字段不变 */ },
    /// Rendered HTML annotations on a `.html`/`.htm` attachment, linked HTML file, or inline HTML preview block.
    Html {
        target: AttachmentAnnotationTarget,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        viewport: Option<HtmlViewport>,
        entries: Vec<HtmlAnnotationEntry>,
    },
}
```

> **`.html` 附件同时存在 Rendered 标注 + Source 源码行号附注怎么办？**
> - Rendered 态产生的条目落在 `AttachmentAnnotationGroup::Html { target }`；
> - Source 源码态产生的划词行号附注沿用既有 `AttachmentAnnotationGroup::Text { target, entries: [{ viewMode: "raw", lineStart, lineEnd, ... }] }`；
> - 输出给 Agent 时，同一目标的渲染态与源码态条目在同一个 `# <path>` 标题下自然合并展示（源码态带 `(L42-L45)` 行号提示，渲染态带 `### 1.` 结构化块），避免拆出两个重复的文件头！

### 5.2 清洗与安全约束（`Coordinator::try_submit` 单一出口）

`sanitize_attachments` 新增 `Html` 分支规则：
- **配额**：单个 HTML 目标上限 `50` 条（`MAX_ATTACHMENT_ANNOTATIONS_PER_TARGET`），整次请求总上限 `300` 条（`MAX_TOTAL_ANNOTATIONS`），连续重排 `number = 1..=N`。
- **空批注校验**：
  - `Element` / `Area`：`note` 允许为 `None`（trim 后为空即置 `None`），非空截断至 `2000` 字符；
  - `Text`：`quote`（折叠空白后）或 `note`（trim 后）任一为空则直接丢弃该条目。
- **反注入净化**：
  - `label`（≤80）、`selector`（≤256）、`htmlSnippet`（≤200）、`container`（≤128）、`prefix`/`suffix`（≤32）全部通过 `sanitize_inline_label` 剔除 C0/C1 控制字符、换行符（`\r`/`\n`/`\u{2028}`/`\u{2029}`），防止恶意 HTML 属性或文本注入伪造 `[files]` / `[user_annotations]` / `# <path>` 分节符！
  - `Area.elements` 最多保留 **5 个**；`totalElements` 夹紧为 `>= elements.len()`。
  - `bbox.w` / `bbox.h` 需 `> 0` 且 `<= 100_000`，`viewport` 夹紧在 `1..=16_384`。
- **目标鉴权**：
  - `Attachment`：按 `index` / `assetId` / `path` 解析为请求已声明的合法附件路径；
  - `LinkedFile`：复用既有 `authorized_linked_files` 白名单校验；
  - `InlineHtml`：校验 `block_index` 小于请求消息中实际解析出的 HTML 围栏块数量（防伪造越界索引）。

### 5.3 iOS 线协议与历史回放扩展

1. **能力协商（`Caps`）**：
   - 在 `src-tauri/src/ios/wire.rs` `Caps` 与 `ios/Packages/AskHumanKit/Sources/AHProtocol/Messages.swift` `Caps` 中新增：
     ```rust
     #[serde(default, skip_serializing_if = "is_false")]
     pub html_annotations: bool,
     ```
   - 仅当 `Caps.html_annotations == true`（且 `request.annotatable == true`）时，iOS 端展示 `.html` 附件与内联 HTML 预览块的标注工具栏；连接旧版 Mac 时自动隐藏，绝不出现「标了却被 Mac 静默丢弃」。
   - 同步补充 `ios/Fixtures/wire-v1/` 增量 fixture 并同时跑通 Rust + Swift `AHProtocolTests`。
2. **提交路径（`answer.submit`）**：
   - 复用既有 `AnswerSubmit.attachmentAnnotations`，iOS 上行时：
     - `.html` 附件：`target: { kind: "attachment", assetId: "..." }`（**不含 Mac 路径**）；
     - 内联 HTML 块：`target: { kind: "inlineHtml", blockIndex: 0, label: "..." }`（**不含 Mac 路径**）。
   - Mac 端 `src-tauri/src/ios/gateway.rs` 将 `assetId` 解析为本地权威路径后交 `Coordinator::try_submit` 统一清洗与持久化。
3. **历史只读回放（`SessionAttachmentAnnotation`）**：
   - `SessionAttachmentAnnotation.kind` 扩展支持 `"html"`（原有 `"text"` | `"image"` 保持不变）；
   - 新增可选字段 `viewport?: HtmlViewport`、`htmlEntries?: [HtmlAnnotationEntry]`、`blockIndex?: Int`（当目标为内联 HTML 时给出块序号，名称用 `"inline-html-preview #1"` 或标题，**绝不下发 Mac 磁盘路径**）。
4. **本地 SQLite 历史**：
   - 复用现有 `exchanges.attachment_annotations_json` 列，无需变更 `SCHEMA_VERSION`。

---

## 6. 给 Agent 的输出协议

### 6.1 文本输出（CLI `stdout` & MCP 文本块）

严格复用 `[user_annotations]` 区块，保持正文附注与既有 Markdown/图片附件格式 **100% 不变**；HTML 标注采用 **Agentation `Standard` 骨架 + React Grab 单行 HTML + W3C `TextQuote` 上下文**，按 `# <target>` 分组：

```text
[user_annotations]
> 正文里选中的某句话
正文附注保持现有格式完全不变

# /abs/path/prototypes/pricing.html (rendered, viewport 720×540)
### 1. button "Start Free Trial"
Location: main > section.pricing-grid > div.card:nth-of-type(2) > button#pro-cta
HTML: <button id="pro-cta" class="btn btn-primary">Start Free Trial</button>
Position: x:384, y:412 (180×44px)
Feedback: 主按钮视觉层级不够突出，换品牌蓝渐变并增加圆角到 10px

### 2. area (3 elements: h3 "Pro", p "$29/mo", ul.features)
Container: section.pricing-grid > div.card:nth-of-type(2)
Area: x:340, y:180 (260×210px)
Elements:
- h3 "Pro" (`div.card:nth-of-type(2) > h3.plan-title`)
- p "$29/mo" (`div.card:nth-of-type(2) > p.price`)
- ul.features (`div.card:nth-of-type(2) > ul.features`)
Feedback: 这块卡片内边距太紧，上下各加 8px 呼吸感

### 3. text in p.footnote
Location: main > footer > p.footnote
Selected: "billed annually"
Context: "All prices in USD, [billed annually] with 14-day refund."
Feedback: 改为支持月付/年付切换说明

### 4. area (empty space)
Container: main > section.pricing-grid
Area: x:296, y:180 (44×210px)
Feedback: （无单条说明，见主回复中对 ④ 的引用）

# /abs/path/prototypes/pricing.html (L14-L16)
> --card-gap: 12px;
源码里的变量建议直接提到 :root 里统一管理

# inline-html-preview #1 (viewport 680×320)
### 1. svg (revenue-chart)
Location: div.dashboard > div.chart-wrap > svg#rev-chart
HTML: <svg id="rev-chart" role="img" aria-label="Q4 Revenue"></svg>
Position: x:24, y:76 (632×196px)
Feedback: 柱状图 Y 轴缺少单位 k，且深色模式下坐标线对比度太低

### 2. button "Export CSV"
Location: div.dashboard > header.toolbar > button.export-btn
HTML: <button class="export-btn" type="button">Export CSV</button>
Position: x:548, y:18 (108×32px)
```

> **空批注条目的输出约定（H7）**：
> - 当 `Element` / `Area` 留空批注时，**省略 `Feedback:` 行**（如上方 `# inline-html-preview #1` 的 `### 2.`），不输出噪点占位文案，模型可直接对照编号 `### 2.` 理解用户在 `[user_input]` 中写的「把 ② 移到 ① 左上角」。
> - 当 `Area` 命中超过 5 个语义元素时，标题写 `area (8 elements: … +3 more)`，`Elements:` 仅列出前 5 个并在末行注 `- … +3 more`。

### 6.2 JSON 输出（`AskHuman --json`）

在既有 `attachment_annotations` 数组中直接包含 `kind: "html"` 分组：

```json
{
  "attachment_annotations": [
    {
      "kind": "html",
      "target": {
        "kind": "inlineHtml",
        "blockIndex": 0,
        "label": "Revenue Dashboard"
      },
      "viewport": { "width": 680, "height": 320 },
      "entries": [
        {
          "number": 1,
          "kind": "element",
          "label": "svg (revenue-chart)",
          "selector": "div.dashboard > div.chart-wrap > svg#rev-chart",
          "htmlSnippet": "<svg id=\"rev-chart\" role=\"img\" aria-label=\"Q4 Revenue\"></svg>",
          "bbox": { "x": 24, "y": 76, "w": 632, "h": 196 },
          "note": "柱状图 Y 轴缺少单位 k，且深色模式下坐标线对比度太低"
        }
      ]
    }
  ]
}
```

### 6.3 `--show-last` 输出

复用既有 `render_show_last_combined`，每组按目标缩进展示：
```text
user_annotations:
  # inline-html-preview #1 (viewport 680×320)
    1. [element] svg (revenue-chart) (div.dashboard > div.chart-wrap > svg#rev-chart)
       柱状图 Y 轴缺少单位 k，且深色模式下坐标线对比度太低
    2. [element] button "Export CSV" (div.dashboard > header.toolbar > button.export-btn)
       (no note)
```

---

## 7. 双端交互与视觉体验设计

### 7.1 桌面端（Desktop Popup & History）

#### A. `.html` / `.htm` 附件预览栏（`AttachmentPreviewPanel.vue`）
- **顶栏布局**（对齐图片标注面板与 Markdown 面板）：
  - 左侧：文件名 + 标注数量角标；
  - 中部/右侧：
    - 渲染态时展示 macOS 原生风格分段工具栏 **`[ 浏览 | 选元素 | 框选区域 | 划文字 ]`**（快捷键 `V` / `E` / `B` / `T`，`Esc` 取消当前气泡或切回「浏览」）；
    - 最右侧保持既有的 **`[ 预览 | 源码 ]`** 切换按钮（切换至「源码」时无缝切到既有的源码行号划词标注体验，数据互不丢失，点击底部抽屉条目自动切回对应视图）。
- **视觉反馈（沙箱内 closed ShadowRoot）**：
  - **选元素**：鼠标移动实时渲染 `1.5px` 主题紫高亮框（`var(--accent-annotation)`：`#AF52DE` 浅色 / `#BF5AF2` 深色 + 白色外描边 halo，统一 AskHuman 附注视觉语言）与左上角浮动标签条（如 `button#pro-cta · 180×44`）；点击锁定并落标 `①`。
  - **框选区域**：按下拖拽绘制半透明填充虚线框，拖拽过程中**实时淡高亮**框内命中的语义叶子（参考 Agentation 直接操作 DOM 节点、零重绘抖动），右下角实时显示命中计数（如 `3 elements` / `Empty area`）；松手落标 `②`。
  - **划文字**：激活 `user-select: text !important` + `selectstart` 捕获保护；松手后用 `CSS.highlights` 渲染柔和选区底色，在选区末尾旁展示 `③` 小徽章。
- **宿主浮窗气泡（Host-Rendered Popover）**：
  - 复用图片标注已验证的 **4 向严格外置避让算法**（气泡绝不遮挡刚选中的元素/框选区/文字选区），macOS 毛玻璃材质，顶部显示紧凑元素徽章（如 `① button "Start Free Trial"` + 单行 `selector` 预览，hover 可看完整 HTML 摘要），中间自动聚焦多行输入框（选元素/框选 placeholder：`添加批注（可选，直接 ⌘↵ 仅保留编号）`；划文字 placeholder：`输入批注…`），底部 `[ 删除 ] / [ 取消 ] / [ 完成 ↵ ]`。

#### B. 消息内联 ```` ```html preview ```` 块（`MarkdownContent.vue`）
- **无痕呈现（桌面默认，自动预览专属）**：页面没有自己的外壳（无代码块底色、无标题栏），像一段正文融在消息里——沿用消息的字体、字号与颜色，背景透明，高度随内容自适应（上限 1600px，更高时在块内滚动）。页面在沙箱内拿到应用的主题变量（`--background` `--foreground` `--primary` `--viz-series-1…6` `--font-size-base` 等，运行时读取，随明暗主题；与既有 `--ah-*` 并存，增量不改旧值）。其中 `--background` 是该块背后实际绘制的底色（沿祖先链把半透明背景叠到最近的不透明底色上；窗口透出时叠在窗口底色上），而不是固定的窗口底色——页面用 `--background` 给自己铺底（Codex 的约定）时，在便笺卡片、引用等有色底里才不会露出一块色差矩形。入口是页面上方一行静态页眉，与 iOS 同一设计：左边说明文字「HTML 预览」，右边直接是图标按钮 `[ 源码 | 标注 (N) | 展开 | 复制 ]`（「标注」带紫色数量角标，没有标注时无角标）。这一行没有填充与分隔线，**不吸顶、不悬浮、不随悬停显隐**，随正文一起滚走，所以连续几个预览读起来是「正文 + 每块上方一行小字」，而不是几个各带控件的卡片。没有边框可以分开一连串预览，页眉必须明显靠向自己下面的预览，否则读起来像上一个预览的页脚：所以预览块上边距是 `1.4em`（大于块间距 10px，随字号；与标题的上边距大于下边距同理），消息里的第一块不留上边距。页眉与代码块、表格的栏共用同一套按钮样式与手势，只是没有底色和边线。「源码」态恢复为普通代码块外观，页眉仍在其上。点「预览」手动展开的普通 ```` ```html ```` 块仍保持原先的带框卡片外观，页面按原样显示、不替它决定文字色和底色（H13，§7.5），主题变量照常提供。
- 内联块默认处于紧凑「浏览」态，页眉里的 `[ 源码 | 复制 | 展开 ]` 旁有 **`[ 标注 (N) ]`** 按钮（仅当 `annotatable && !readonly` 或历史有标注时显示）：
  - **浏览选字（H11）**。在正文内直接拖选，选区旁显示「添加附注」。点它后到侧栏写批注。点工具栏的「标注」仍可直接进入选元素模式。
  - **大屏舒适标注**：点击「展开」将该内联 HTML 块同步打开到右侧宽屏 `AttachmentPreviewPanel`（与 `.html` 附件共享同一套大视口标注画布），两侧通过统一 `inlineHtml:<blockIndex>` target key 实时双向同步，关闭侧栏后内联块上的 ①②③ 徽章与角标立即一致。

### 7.2 iOS 端（SwiftUI + `SandboxedHtmlWebView` + `WideBlockViewer`）

严格遵循我们在 `v0.20.0` 刚刚打磨定型的 **iOS 26 Monochrome Liquid Glass** 视觉与交互规范：

- **`.html` 附件（`AssetViews.swift` + `HtmlAnnotationViews.swift`）**：
  - 顶部增加 **`[ 预览 | 源码 ]`** 分段控件（与 Markdown 附件一致），源码态支持既有行号/划词附注，预览态进入 `HtmlAnnotationWorkspaceView` 标注画布；全端标注色统一为系统紫（`#AF52DE` / `#BF5AF2` / `Color.purple`）。
  - 底部悬浮 **Monochrome Liquid Glass Dock**：`[ 浏览 | 元素 | 框选 | 划字 ]`（图标 + 短文字，`.fixedSize(horizontal: true, vertical: false)` 永不出现 `...` 截断）；`WKWebView.scrollView` 预留底部 `contentInset` 防止页面底端内容被悬浮坞遮挡。
  - **宿主悬浮 Liquid Glass 输入卡 + 自动滚动避让**：选中目标或点击已有徽章/已标注元素后，底部工具栏切换为贴键盘上方悬浮的 **Monochrome Liquid Glass 输入卡**（`.glassEffect(.regular, in: .rect(cornerRadius: 22))`，四边对称圆角，避免 iOS 26/27 `.popover` 箭头压扁圆角与键盘裁切）；宿主监听 `UIResponder.keyboardWillChangeFrameNotification` 动态扩展 `scrollView.contentInset.bottom` 并将目标元素平滑滚到卡片上方的无遮挡可视区，编辑期间仍允许自由滚动查看上下文。
  - **各工具触控手势设计**：
    - `浏览`：`scrollView.isScrollEnabled = true`，页面原生点击/滚动 100% 保留。
    - `元素`：`scrollView.isScrollEnabled = true`（允许滚动找元素），**单指轻点**（通过 `touchstart`/`touchend` 直接拾取，兼容 Mobile WebKit 非交互节点）命中目标元素高亮并弹出底部输入卡；再次轻点已标注元素或点按 `①②③` 徽章（44pt 触控热区 + `touchend` 直连）直接重开该条编辑/删除卡。
    - `框选`：临时锁滚动（禁用 `isScrollEnabled` 与 `panGestureRecognizer`）并启用 `.interactiveDismissDisabled`，**单指拖曳**即可流畅画虚线框，松手即弹出底部输入卡；编辑态或切回其他工具立即恢复滚动。
    - `划字`：`scrollView.isScrollEnabled = true`，激活 `user-select: text !important` + `selectstart` 捕获拦截并监听 `selectionchange` 同步 `hasTextSelection`；用户长按唤起 iOS 原生选字放大镜与手柄，选定后通过自定义 `AnnotatableHtmlWKWebView.buildMenu` 菜单项 **「添加附注」** 触发底部输入卡并自动清空选区。
- **内联 ```` ```html preview ```` 块（`WebMarkdownView.swift` + `render.js` + `style.css` + `WideBlockViewer.swift`）**：
  - **无痕呈现（自动预览专属）**：与桌面同一套规则——页面没有自己的外壳，沿用消息的字体（随 Dynamic Type）与颜色，背景透明，高度随内容自适应（上限 1600，更高时在块内滚动），页面拿到与桌面同名的主题变量（`--background` 取该块背后实际绘制的底色）；一条消息里前 4 个自动预览立即绘制，之后的以源码态开始并给出提示。手动展开的普通 ```` ```html ```` 块仍是带框卡片，顶栏保留原先的四个按钮，页面按原样显示（H13，§7.5）。
  - **静态页眉行（自动预览专属）**：每个自动预览上方一行小字——左边是说明文字「HTML 预览」，右边直接是图标按钮 `[ 源码 | 标注 (N) | 展开 | 复制 ]`（「源码」切换预览与源码，处于源码态时高亮；「标注」仅当 `annotatable && !readonly` 或已有标注时出现，有标注时带紫色数量角标）。这一行没有卡片的填充与分隔线，**不吸顶、不悬浮、不跟随**，随正文一起滚走，所以连续几个预览读起来是「正文 + 每块上方一行小字」，而不是几个各带控件的卡片。没有边框可以分开一连串预览，页眉必须明显靠向自己下面的预览，否则读起来像上一个预览的页脚：所以页眉与上方内容的间距是块间距（10px）的两倍多（预览块上边距 `1.4em`，约 24pt，随字号；与标题的上边距大于下边距同理），页眉到自己预览第一行的距离则小得多（UI 测试要求前者至少是后者的两倍）；消息里的第一块不留上边距。按钮热区 40 × 36pt（图标 17pt），最右一个与正文右缘对齐；页眉行就是页内的 DOM 栏（与代码块、表格的栏同一套按钮与手势），只在样式上更安静。比屏幕还高的预览，页眉只在块顶：读到中段时要回到块顶，或随时点「展开」。
  - **为什么不用悬浮控件**：试过两版后定下的取舍（2026-12，真机上看过）。先做过 App 在网页上叠一层原生圆形玻璃按钮 +「⋯」菜单，高块里还吸附跟随；结果是连续三个预览就有三个圆钮，显得杂乱，吸附跟随的按钮打扰阅读。这也不合 Liquid Glass 的用法——Apple 建议玻璃只用于浮在内容之上的导航层，避免与内容在静止时相交。动作直接摆出来而不收进菜单，是因为只有四个，且「标注」要让人一眼找到（系统的下拉菜单指南也不建议把主要动作藏进菜单）。
  - 点「标注」以「元素」模式直接拉起全屏 `WideBlockViewer`（点「展开」仍默认「浏览」模式），在全屏 `HtmlAnnotationWorkspaceView` 中使用与 `.html` 附件完全一致的 Liquid Glass Dock 与底部输入卡；关闭全屏返回消息流，页眉上的数量与底部「附注」列表（含每行一键删除图标与左滑删除）自动更新。自动预览展开后保留消息里的主题变量、字体和深浅外观（§7.6）。手动预览和附件在全屏也提供主题变量，页面未指定的颜色和底色由浏览器决定（§7.5）。

- **浏览选字（H11）**。长按网页文字后，系统菜单在「复制」旁提供「添加附注」。从内联预览进入全屏时继承选区。已展开的网页和 HTML 附件直接打开当前页的编辑卡。

### 7.3 底部「附注」汇总抽屉与历史只读回放

- **统一汇入底部「附注」面板**：
  - 按目标分组展示：消息正文 → 各附件（`.html` 文件归并渲染态 + 源码态）→ 内联 HTML 预览块（`内联 HTML 预览 #1`）→ 回复图片；
  - 每条条目显示 `①` 徽章 + 类型图标（元素 / 框选 / 文字）+ 元素名或摘录 + 批注预览 + 删除按钮；
  - 点击条目自动打开/滚动到对应附件侧栏或内联 HTML 块，并发送 `ah-html-focus-annotation` 触发目标脉冲高亮。
- **历史只读回放**：
  - Desktop 历史窗口（`HistoryView`）打开历史中的 `.html` 附件或内联 HTML 块时，以 `readonly: true` 模式自动回放所有 ①②③ 徽章、框选虚线与文字高亮；点击任意徽章可只读查看当时提交的批注内容与 DOM 定位摘要。
  - iOS 会话历史查看器同理读取 `SessionAttachmentAnnotation(kind: "html")`，点击可打开只读 `SandboxedHtmlWebView` 回放标记。

---

### 7.4 直接选字的行为和验证（H11，2026-12-14）

- **适用范围**　可标注的提问中，自动预览的网页、从 HTML 代码手动打开的预览、展开阅读器和 HTML 文件均可用。只读历史、不能标注的请求、空白选区和网页内的表单输入或可编辑文本不提供此入口。
- **选字与确认**　浏览模式保留复制、点击和滚动。调整或取消选区不会创建批注。专用「划文字」仍用于网页禁止选字的情况。桌面在该模式松手即编辑，iOS 沿用系统菜单。保存文字标注仍须填写意见。
- **位置与归属**　内联页只处理选区。选中时仅报告状态和桌面定位矩形，点击入口后交出原文、前后文和元素选择器。侧栏或全屏载入后，按原文和上下文重新定位，适应不同宽度下的换行。动态页面已移除原文时保留原引用和初始位置。保存后按原网页序号或附件归组。已展开同一网页时继续使用当前侧栏。
- **验收**　macOS 安装版的隔离提问中，分别拖选内联网页和 HTML 附件的文字，保存并提交。返回的两条文字标注明确归属 `inlineHtml` 和 `attachment`，引文、意见和位置正确。另在 WKWebView 和 Chromium 验证手动预览、同一侧栏再次选字。iPhone 16 Pro 模拟器用[界面测试](../../ios/AskHumanUITests/AskHumanAnnotationUITests.swift)核对内联、全屏、附件和原有正文附注。
- **选字按钮外观（H12）**　附件预览的通用按钮样式曾把浮动按钮的背景覆盖成透明，深色弹窗中的浅色字会融入白色网页。现在[选字按钮](../../src/views/popup/popup.css)在默认和悬停状态都沿用正文样式。检查常驻收件箱和普通合并弹窗，分别组合深浅两种弹窗主题与深浅两种网页。自动、手动、展开和附件预览都应与正文按钮同色、同圆角，页面线条不能透过底色。

### 7.5 网页按原样显示：默认文字色与底（H13，2026-12-16）

- **问题**　附件 `.html` 和手动展开的 ```` ```html ```` 卡片原先会替页面声明 `color-scheme`，并把页面没设的文字色、链接色和底色指向应用主题。agent 写的报告常常只给 `body` 铺了浅灰底、给卡片铺了白底，却不写文字色：在深色窗口里这些文字被设成近白色，叠在页面自己画的浅色底上，几乎看不见。
- **现在**　这两类页面按页面原样显示，像浏览器标签页：应用不再注入 `color-scheme`，也不再给文字、链接或底色设值，只保留字体、行高、页边距、高度重置和主题变量（`--ah-*`、`--background`、`--foreground` 等，页面要用才用）。页面没设的，文字是浏览器默认的黑色，底是白纸，窗口深浅都一样。页面自己写了 `color-scheme` 或 `prefers-color-scheme` 的，用它选的外观绘制，仍跟随窗口外观。自动无痕预览不变（它展开后的外观见 §7.6）。
- **白纸与深色画布**　页面后面垫一层「纸」，用来补上浏览器给标签页画的画布：
  - 默认是白色。
  - 只写了 `color-scheme: light dark`、没自己铺底的页面，在深色窗口里应得到浏览器的深色画布，不能被白纸盖住（白字叠白底）。所以页面把「按它自己的外观得到的画布颜色」报告给宿主：桥脚本在页面解析完成和 `prefers-color-scheme` 变化时，用一个 `color: Canvas`（行内 `!important`，页面的规则改不了它）的探针读出画布的实际颜色，以带 nonce 的 `ah-html-canvas` 消息发出；宿主只接受 `rgb(r, g, b)`（三个 0–255 的数），其余丢弃，再写进框架自己的 `background-color`。换页面或换主题时先回到白色，等新页面报告。
  - 不能只靠样式表：浏览器只在窗口不透明时给框架画画布。桌面毛玻璃或半透明材质的窗口和 iOS 的消息网页视图都是透明的，里面的框架没有画布。固定白纸会让深色画布页白字叠白底，`Canvas` 又会让没声明外观的页面黑字叠黑底。让页面自己报告，两种宿主里结果一致。
  - 自动无痕预览没有纸：不上报，也不接受上报。
- **iOS 的顶层网页视图**　附件预览（`AnnotatableHtmlWKWebView`）和展开阅读器（`SandboxedHtmlWebView`）本身就是顶层网页视图，现在保持不透明：浏览器自己画白纸，页面声明深色外观时画深色画布。以前它们设成透明，把这层画布也去掉了。
- **取舍**　完全没写样式的页面在深色窗口里是白底黑字，和浏览器一样，而不是融进窗口。页内查找的高亮和标注覆盖层的颜色仍跟随窗口深浅，在白纸上有对比，与页面自己的配色不一定协调。自动无痕预览沿用消息的字体和颜色，所以没写文字色但铺了浅底的页面在深色窗口里仍可能难读；这一类按决定未改。
- **验收**　用同一组页面（没写文字色的浅色报告、完全没写样式的片段、只写 `color-scheme: light dark`、用 `prefers-color-scheme` 的双配色、自己做了深色的、只有 `<html>` 和 `<body>` 的最小文档）检查附件面板和手动卡片，深浅两种窗口主题各一遍，另在透明和不透明的网页视图里各一遍：没写样式的页面都是白底黑字，只写了 `color-scheme: light dark` 的页面在深色窗口里是深色画布白字，用 `prefers-color-scheme` 和自己做了深色的页面不受影响，自动预览不变。桌面另用安装好的开发实例在真实窗口里（深色主题）核对手动卡片和附件面板，附件之间切换时纸会回到白色。iOS 在 iPhone 模拟器的真实应用里核对手动卡片（深色和浅色）和 HTML 附件（深色）。单元测试覆盖样式表（纸与自动预览的底）、上报消息的校验和宿主的写入，换回未修复的源码时这些测试会失败。

### 7.6 HTML 预览的写法说明与展开外观（H14，2026-12-16）

- **问题**　三件事连在一起。一是自动预览只有按主题来写才会在深浅窗口里都读得清：页面自己铺了浅色底、却不写文字色的，在深色窗口里是近白色文字叠浅底（§7.5 的「取舍」）。Codex 的做法是一份写作约定加宿主强制的基础样式，没有运行时的对比度保护；AskHuman 已经发布同一套变量（`src/lib/htmlSandboxTokens.ts`），缺的是让 agent 知道。二是这些细节不能写进全局提示词：MCP 工具描述、`--agent-help` 正文和托管规则每次对话都带着，所有 agent 为它付 token。三是 H13 之后，自动预览展开（桌面侧栏、iOS 全屏）也按白纸画，用主题变量写的页面在深色窗口里成了白纸上的近白色文字。
- **按需说明**　只有一篇，只讲 HTML 预览：消息里能用的其他格式（mermaid、链接、脚注等）是标准 Markdown，模型本来就会写，不设说明，也不做多专题或注册表。
  - 入口：CLI `AskHuman help html`（不分大小写，`html` 后面的词忽略，纯打印、不连 daemon、不开窗口），是 D19「`help` 后面的别的词显示 `--agent-help`」的唯一例外。它在权限记忆的自调用白名单里（恰好 `help html` 这两个词，`permission_memory.rs::self_call_usage_allowed`），agent 读它不弹审批；其他 `help …` 仍弹窗（D19）。MCP 不设入口，原因见下面的「MCP 为什么没有自己的入口」。调用形状见 [`ask-call-shapes.md`](./ask-call-shapes.md) D20。
  - 正文在 `src-tauri/src/cli/html_guide.rs`，中英各一份，按界面语言（`general.language`）选，和 `--agent-help` 一样。内容：三种显示方式（自动预览、手动展开的卡片、`-f` 附上的 `.html` 整页）；主题：不要写死浅色或深色配色，颜色从 CSS 变量取（`--foreground`、`--background`、`--card`、`--muted`、`--border`、`--primary`、`--viz-series-1` 到 `--viz-series-6` 等），不设页面背景，自己铺了面板就在同一元素上写文字色，不要用 `@media (prefers-color-scheme)` 选色（应用的主题覆盖是给 `<html>` 加类名，不是原生外观，窗口里的 `prefers-color-scheme` 跟随系统，可能与应用自己的主题设置不一致）；限制（离线、256 KB、前 4 个预览立即绘制、最高 1600 px、可批注、IM 渠道收到代码块）。
  - 常驻文字只留指针：CLI `<Message>` 那一行的括号里，原来的写法说明改成「```` ```html preview ```` 会内联绘制 HTML，写之前先运行 `AskHuman help html`」；MCP `ask` 描述里同一处改成「(Markdown; ```` ```html preview ```` draws inline HTML, so run `AskHuman help html` in a shell before writing one)」。原来的「普通 ```` ```html ```` 保持代码展示」「`files` 里的 `.html` 也会渲染」这些细节只在按需说明里讲。MCP 的工具列表比原来小 88 字节（约 22 个 token，实测 10587 → 10499 字节，体积预算 10750 没动），`files` 参数的说明不动，CLI 的行数不变（英文那一行 +9 字节，中文 −6 字节）。逐字文本以代码为准（`src-tauri/src/cli/help.rs`、`src-tauri/src/mcp/ask.rs`）。
  - 一致性：`src/lib/htmlGuide.test.ts` 把说明里的 256 KB、1600 px、前 4 个预览与前端常量对齐，说明里写到的每个变量都要在深浅两套 `sandboxTokenDeclarations` 里有声明，中英两份提到的变量一致；Rust 测试检查两种语言的事实一致、CLI 的 `<Message>` 行指向 `help html`、MCP 描述指向 `AskHuman help html` 且 `ask` 没有 `help` 参数、工具列表仍在体积预算内、`help html` 在自调用白名单里而别的 `help` 写法不在；`scripts/help-word-smoke.mjs` 用真实二进制检查 `help html` 不开窗口。
  - MCP 为什么没有自己的入口：最初的做法是给 `ask` 加一个独占参数 `help: "html"`（同一天实现过）。用户复核时追问「会不会导致参数的 require 之类的不对」和「这是 MCP 加帮助信息的最佳实践吗」。查下来：schema 没有问题（`ask` 本来就没有 `required`，改前改后只差 `help` 这一条可选属性，参数互斥靠运行时检查，D16）；但它不是最佳实践。MCP 规范里没有「使用说明」的专门机制：`instructions` 和工具描述是常驻的，与「细节不放常驻文字」冲突；Resources 由客户端决定放不放进上下文，模型不一定能自己去读；「模型用到才取」按规范的分工是工具。而 `help` 不问任何人，不属于 D4 的三种形状，放进 `ask` 还会让转录视图把读一次指南识别成一次没有答案的 AskHuman 提问（实跑 `detect_askhuman`：内容是 `{"help":"html"}`）。独立工具（估算）要比那个参数多约 100 字节、超出体积预算，还得逐个 agent 验证审批。用户的决定是「都走 cli 不行吗」：MCP 模式的 agent 是编码 agent，有 shell，工具描述里的指针让它们运行 `AskHuman help html`，一条路径、不动 MCP 的工具集；没有 shell 的 agent 读不到说明，行为和没有这篇说明时一样。同一轮查出 CLI 的这条命令不在自调用白名单里（实跑 `self_call_usage_allowed(["help","html"])` 为 false），用户同意补上，所以现在是白名单里的一条。
- **展开外观**　自动预览展开后沿用它在消息里的外观，附件和手动展开的卡片仍是 H13 的白纸。块外壳上本来就有 `data-html-preview="auto|manual"`，展开时把它带出去。
  - 桌面：展开负载多一个 `htmlPreview`（`auto` 或 `manual`），侧栏对 `auto` 用 `seamless` 的面板版：透明底、应用的字体和颜色、主题变量、链接色，`color-scheme` 随窗口，页面撑满侧栏并在其中滚动，页边距 16 px；框架本身透明，露出侧栏的底。对 `manual` 和附件不变。
  - iOS：消息网页视图发出的展开消息，对自动预览多带 `preview: "auto"`、`dark`（读取变量时的深浅）和 `tokens`（消息发布给页面的那组 `--name: value;`）。阅读器据此（`HtmlPageLook.themed`）给页面同样的 `color-scheme`、变量、文字色、字体和链接色，页面站在 `--background`（画在 `<html>` 上，页面自己写的 `body` 底仍然盖在上面）上。`tokens` 只接受纯声明（非空、不超过 16 KB、不含 `<>{}\` 和 `/*`），否则按纸，因为这段文字最终落在页面的 `<style>` 里。深浅固定在展开的那一刻，阅读器开着时系统切换主题，页面不跟着变。其余（附件、手动卡片）仍是 `.paper`。
- **取舍**　没读过说明的 agent 行为不变：自己铺了浅色底却不写文字色的自动预览，在深色窗口里仍可能难读，是否读说明由 agent 决定，没有做运行时的对比度保护（那会是对页面的猜测）。手动展开的卡片和附件里用主题变量写的页面，按纸画而变量取应用当前主题的值，深色窗口里可能是近白色文字叠白纸（iOS 内联的手动卡片上见过）；说明里讲明了主题写法属于自动预览，整页自带配色的用附件。Windows 的 WebView2 没有做原生验证。
- **验收**　单元测试：样式表与框架（面板里的 `seamless` 与纸）、展开负载、面板对 `auto`、`manual`、附件的选择、iOS 展开消息的负载与变量校验、说明与常量的一致、CLI 与 MCP 的措辞和体积预算、自调用白名单只放行恰好 `help html`。真实二进制（`./scripts/install.sh` 装到开发实例）：`help html` 中英两份，`--agent-help` 里的指针行，MCP 以 stdio 拉起后的 `tools/list`（描述里的指针、`ask` 没有 `help` 参数），`scripts/help-word-smoke.mjs`。桌面在开发实例的真实窗口里，深浅两种主题下，自动预览展开后的侧栏与它在消息里的样子一致，手动卡片展开后仍是白纸黑字。iOS 在模拟器的真实应用里，自动预览展开（深浅）是主题外观，手动卡片展开是白纸，并跑过 18 个标注界面测试。

## 8. 工程分期与验证计划

> 以下 P1–P4 为内部工程分期；待本规格审阅通过后，可按需选择一次性端到端交付或分阶段合并。

### P1：共享契约、Rust 后端模型与输出协议
- **文件**：`src-tauri/src/annotations.rs`、`src-tauri/src/cli/output.rs`、`src-tauri/src/ios/wire.rs`、`ios/Packages/AskHumanKit/Sources/AHProtocol/Messages.swift`、`ios/Fixtures/wire-v1/`
- **内容**：
  - `AttachmentAnnotationTarget::InlineHtml`、`AttachmentAnnotationGroup::Html`、`HtmlAnnotationEntry`、`HtmlAnnotationKind` 完整序列化/反序列化；
  - `sanitize_attachments` 清洗、配额、重排、反控制字符注入与 `InlineHtml` 索引校验；
  - `[user_annotations]` 文本渲染（Agentation Standard + React Grab 摘要 + 合并同文件 Rendered/Source 头）、`--json` 与 `--show-last` 输出；
  - `Caps.html_annotations` 能力位与 `SessionAttachmentAnnotation` 历史投影 + 跨语言 wire fixture 双向测试。

### P2：共享沙箱标注引擎（零依赖 JS Runtime）
- **文件**：`src/lib/htmlAnnotatorRuntime.ts`（编译产物内联注入桌面 `htmlSandbox.ts` 与 iOS `Resources/HtmlAnnotator/annotator.js`，确保桌面与 iOS 使用**完全同一份**核心 DOM 识别、HTML 摘要、区域剪枝与 `user-select` 解锁逻辑！）
- **内容**：
  - Pre-author 闭包 API 快照 + `nonce` 鉴权桥 + closed ShadowRoot 视觉层；
  - 四态切换（`browse` / `element` / `area` / `text`）与三层 `user-select: none` 防阻断；
  - Agentation 语义路径 + React Grab 单行 HTML 净化 + 区域语义叶子剪枝/公共容器/5 元素上限 + W3C `TextQuoteSelector` & `CSS.highlights` / 矩形回落；
  - Vitest + jsdom/happy-dom 单元测试全覆盖（含 `user-select: none`、`onselectstart="return false"`、Shadow DOM、SVG/Canvas、大容器过滤、控制字符属性注入、DOM 篡改防御）。

### P3：桌面端全表面集成（附件面板 + 内联预览 + 抽屉 + 历史）
- **文件**：`src/lib/htmlSandbox.ts`、`src/components/HtmlSandboxFrame.vue`、`src/views/popup/AttachmentPreviewPanel.vue`、`src/components/MarkdownContent.vue`、`src/views/popup/useAttachmentAnnotations.ts`、`src/views/history/`、`src/i18n/locales/*.json`
- **内容**：
  - `HtmlSandboxFrame.vue` 双向桥接、四段工具栏、4 向外置宿主气泡；
  - `.html` 附件 Rendered/Source 双态联动 + 内联 ```` ```html preview ```` 原地标注与展开侧栏同步；
  - 底部「附注」抽屉联动聚焦 + 历史窗口只读回放 + 本地草稿恢复。

### P4：iOS 端全表面集成（附件查看器 + 全屏内联阅读器 + 历史）
- **文件**：`ios/AskHuman/Views/Attachments/HtmlAnnotationViews.swift`、`ios/AskHuman/Views/Markdown/WideBlockViewer.swift`、`ios/AskHuman/Views/Attachments/AssetViews.swift`、`ios/AskHuman/Views/Markdown/WebMarkdownView.swift`、`ios/AskHuman/Views/Markdown/WebPage.swift`、`ios/AskHuman/Resources/WebMarkdown/render.js`、`ios/AskHuman/Views/Request/AnnotationListSheet.swift`、`ios/Packages/AskHumanKit/Sources/AHCore/AnswerComposer.swift`、`ios/AskHuman/Views/History/HistoryDetailScreen.swift`
- **内容**：
  - 复用 P2 同源 `annotator.js` 注入 `AnnotatableHtmlWKWebView`（nonce 鉴权 `WKScriptMessageHandler` + 同步 `CustomEvent` 宿主命令派发）；
  - `.html` 附件 `预览 | 源码` 切换 + Monochrome Liquid Glass Dock（`浏览 | 元素 | 框选 | 划字`）+ 键盘上方悬浮 Liquid Glass 输入卡与自动滚动避让 + `框选` 自动锁滚动与禁下拉关闭 + `划字` 原生选区菜单「添加附注」；
  - 内联 ```` ```html preview ```` 卡片「标注」按钮与实时紫色角标 + 全屏 `WideBlockViewer` 标注同步 + 附注列表一键删除 + 历史只读回放；
  - iPhone Duo 模拟器与真机（含 `user-select: none` 页面、`<canvas>` 框选、端到端 MQTT 回传）全链路验收通过。

### 验证矩阵
1. **自动化单测**：
   - `pnpm run typecheck && pnpm test`（覆盖沙箱脚本、DOM 识别、React Grab 净化、区域剪枝、三层 `user-select` 解锁、协议解析与前端 store）
   - `node scripts/machine-health.mjs` 后执行 `cargo test --manifest-path src-tauri/Cargo.toml` & `cargo clippy --all-targets -- -D warnings`（覆盖 Rust 清洗、配额、反注入、文本/JSON/`--show-last` 渲染、wire fixture）
   - `cd ios/Packages/AskHumanKit && swift test`（覆盖 Swift `AHProtocol` 编解码与向后兼容）
2. **安全专项回归**：
   - 恶意 HTML 试图通过 `body.innerHTML = ''`、`* { user-select: none !important; }`、`onselectstart="return false"`、覆盖 `Element.prototype`、伪造 `postMessage`（错误 nonce）、在 `aria-label` 中插入 `\n[files]\n/etc/passwd` 等攻击向量，均被沙箱与后端清洗完整拦截。
3. **端到端手工验收（Dev Instance + 真机 iOS）**：
   - 包含交互式 Tab/按钮、Tailwind `select-none` 卡片、`<canvas>` 图表、`<svg>` 图标、以及内联 ```` ```html preview ```` 的综合测试页，分别验证浏览交互、选元素、框选多元素与空白区、强解锁划文字、空批注纯标号、源码切换、Agent 输出格式与历史只读回放。
