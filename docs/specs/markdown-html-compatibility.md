# Markdown 里的 HTML 兼容性

2026-12-14 · 第 82 轮调研与决定 D116、D117，第 83 轮补充 D118。用户确认兼容范围后，已在桌面和 iOS 本地实现。

Agent 常把几条结果写进同一个单元格，用 `<br>` 分行。相同输入 `1<br>2` 在修改前的 AskHuman 显示为一串文字，T3 Code 的 Agent 消息和 GitHub 都在同一格中显示两行。问题出在 Markdown 解析阶段。调整列宽无法恢复原本的分行。

## 1. 怎样核对

使用 45 组自行编写的 Markdown 样例，包括表格、折叠、代码、占位符、原生 HTML 结构、属性、链接和图片。离线对照页保留每组输入和六份实际输出（含桌面改动前后），展示时使用统一排版，禁用链接跳转和图片加载。

- **T3 Code Web** 固定在 [63e468df](https://github.com/pingdotgg/t3code/tree/63e468df078e64ef86cfa01834897ae707fb5cda)。在临时目录加载仓库自带的 Words 0.2.2-t3.4 WASM 和原版 [wordsHast](https://github.com/pingdotgg/t3code/blob/63e468df078e64ef86cfa01834897ae707fb5cda/apps/web/src/markdown/wordsHast.ts#L1453-L1516)，运行 [Agent 消息](https://github.com/pingdotgg/t3code/blob/63e468df078e64ef86cfa01834897ae707fb5cda/apps/web/src/components/chat/TimelineAssistantRows.tsx#L72-L90)和[用户消息](https://github.com/pingdotgg/t3code/blob/63e468df078e64ef86cfa01834897ae707fb5cda/apps/web/src/components/chat/TimelineUserMessageRow.tsx#L1460-L1484)两套配置。按[仓库测试](https://github.com/pingdotgg/t3code/blob/63e468df078e64ef86cfa01834897ae707fb5cda/apps/web/src/markdown/wordsHast.test.ts#L13-L24)将过滤后的节点树序列化。仅提取所需的编辑器和会话链接常量及判断，未加载与样例无关的 PR 扩展。另用 jsdom 跑了 5 组[复制表格的函数](https://github.com/pingdotgg/t3code/blob/63e468df078e64ef86cfa01834897ae707fb5cda/apps/web/src/markdown-clipboard.ts#L699-L733)。未启动完整客户端或操作系统剪贴板。
- **GitHub** 只将自拟样例交给[官方渲染接口](https://docs.github.com/en/rest/markdown/markdown#render-a-markdown-document)，分别指定 `gfm` 和 `markdown` 模式。每种模式一次合并请求，按样例标记分出 45 段。没有上传项目内容。以下 GitHub 列以 `gfm` 输出为准，不外推所有页面的点击和样式。
- **AskHuman** 桌面通过 Vite 调用改动前后的 [renderMarkdown](../../src/lib/markdown.ts)。[iOS WebMarkdown](../../ios/AskHuman/Resources/WebMarkdown/render.js)改动前同样关闭原始 HTML。iOS 另有[原生解析路径](../../ios/Packages/AskHumanKit/Sources/AHMarkdown/MarkdownParser.swift)，本轮未将它计入实测列。

## 2. 两家实际怎么处理

T3 的 [ChatMarkdown](https://github.com/pingdotgg/t3code/blob/63e468df078e64ef86cfa01834897ae707fb5cda/apps/web/src/components/ChatMarkdown.tsx#L2349-L2390) 默认解析 HTML，用户发出的消息显式转义。Agent 的 HTML 经过 [T3 自定义过滤规则](https://github.com/pingdotgg/t3code/blob/63e468df078e64ef86cfa01834897ae707fb5cda/packages/shared/src/markdownHast.ts#L214-L259)。其基础规则来自 [hast-util-sanitize 5.0.2](https://github.com/syntax-tree/hast-util-sanitize/blob/5.0.2/lib/schema.js)，共 53 个标签，另有限定属性、协议、父元素等规则。表格和折叠还有[专门的显示组件](https://github.com/pingdotgg/t3code/blob/63e468df078e64ef86cfa01834897ae707fb5cda/apps/web/src/components/ChatMarkdown.tsx#L2016-L2026)。

GitHub 的 [GFM 表格](https://github.github.com/gfm/#tables-extension-)在单元格内解析行内内容，包括[原始 HTML](https://github.github.com/gfm/#raw-html)。GFM 的[标签过滤](https://github.github.com/gfm/#disallowed-raw-html-extension-)只处理其中一部分，平台在生成 HTML 后还会[清理属性并加工结果](https://github.com/github/markup#github-markup)。不能把 GFM 规范直接当作 GitHub 网站的完整允许清单。

| 试验 | T3 Code 的 Agent 消息 | GitHub 的 gfm 输出 |
| --- | --- | --- |
| 表头、正文、单元格中的 `<br>`、`<br/>`、`<br />`、`<BR>` | 都换行，连续两次空一行 | 同左 |
| 行内代码、代码围栏、反斜杠转义和 HTML 实体 | 保留可见的标签文字 | 同左 |
| 源文件单个自然换行 | 保留软换行 | 转为换行元素，`markdown` 模式保留软换行 |
| 换行两侧是粗体、链接或代码 | 保留两侧的行内结构 | 同左 |
| `details` 和 `summary` | 支持默认展开、嵌套和单元格内的折叠 | 同左，另见[官方折叠示例](https://docs.github.com/en/get-started/writing-on-github/working-with-advanced-formatting/organizing-information-with-collapsed-sections) |
| 折叠区中的 Markdown | 前后留空行会解析，紧跟结束标签的星号可能仍是文字 | 同左 |
| 原生 HTML 表格 | 保留跨行、跨列、表尾、对齐和无表头表格。紧凑表格中的星号原样显示 | 同左 |
| `mark`、`u`、`small`、`wbr` | 去掉这些标签，保留可见文字 | 保留 `mark`，其余同左 |
| 样例中的 `style`、`class`、`id`、`title` | 移除自定义样式、类名和通用标题，标识符加前缀 | 移除自定义样式和类名，标识符加前缀，保留标题 |
| `a`、`img`、`picture` | 保留链接和图片，深色图片来源合入元数据 | 样例的外部图片被改写为代理地址，保留主题图片来源 |
| 表单与媒体 | 输入框被限制为禁用的复选框，样例中的视频只剩文字 | 移除输入控件，保留样例的 `video`。未测试播放 |
| `script`、`style`、`iframe` | 这三组示例被转义为可见文字 | 同左 |
| `List<T>`、`<filename>`、`<your-name>` | 分别只剩 `List`、空、空 | 同左 |
| `Map<K,V>`、`<user_id>`、`a < b` | 都保留，具体字符改变了解析结果 | 同左 |

本组输入中两家共同输出的 51 种标签如下。它们的属性、可用位置和最终交互仍受各自规则限制。

- 文本与注音包括 `br b strong i em s strike del ins kbd code samp var tt sub sup q span ruby rp rt`。
- 正文结构包括 `p div section h1 h2 h3 h4 h5 h6 hr blockquote pre ol ul li dl dt dd`。
- 折叠与表格包括 `details summary table thead tbody tfoot tr th td`。
- 链接与图片包括 `a img picture`。示例中的 `source` 由 T3 提前归并，不能由最终输出推断 T3 忽略它。

## 3. 显示与复制的差别

在 T3 中显示 `1<br>2` 后，[复制为 Markdown](https://github.com/pingdotgg/t3code/blob/63e468df078e64ef86cfa01834897ae707fb5cda/apps/web/src/markdown-clipboard.ts#L121-L128)、CSV 和聊天文本都得到 `1 2`，复制为 HTML 才保留 `1<br>2`。同时验证了转义文字仍可作为文字复制。GitHub 渲染接口没有复制按钮，本轮不推断 GitHub 剪贴板行为。

修改前，AskHuman 桌面[从 DOM 复制](../../src/lib/wideBlocks.ts)，会把换行压成空格。iOS WebMarkdown [按原始单元格记下 Markdown](../../ios/AskHuman/Resources/WebMarkdown/render.js)，用表头的 textContent 生成卡片列名。实现时要一起核对复制结果和卡片列名，避免两段表头直接拼接。

## 4. AskHuman 的兼容边界（D117，用户已确认）

- Agent 发来的 Markdown 采用两家共同支持的排版、折叠和结构。用户输入、纯文本、代码和转义示例保留字面内容。现有 Markdown 的自然换行规则不变。
- 不直接照搬会吞字的行为。无法识别的标签和占位符保留原文，重点验证 `List<T>`、`<filename>` 和带尖括号的命令参数。允许的标签只带与语义有关的属性。禁用作者提供的样式、事件、脚本、表单、嵌入页面和任意应用内部属性。
- 链接与图片只走现有 Markdown 的地址校验、文件解析和展示流程。保留原有独立 HTML 预览边界。主题图片选择不新增自动请求。
- 表格换行与 Markdown 的复制往返一起验证。真实换行复制为 `<br>`，反引号或转义示例复制后仍然显示原文。卡片列名用空格，表头和正文按原位置分行。放大、搜索、附注、窄屏与两端原生后备视图都需要单测或界面验证。

对于需要跨行、跨列或没有表头的原生 HTML 表格，按原始结构显示，复制时保留可重现结构的 HTML。

## 5. 实现与验证

[桌面渲染器](../../src/lib/markdown.ts)和 [iOS WebMarkdown](../../ios/AskHuman/Resources/WebMarkdown/render.js)用[相同的标签规则](../../src/lib/markdownHtml.ts)。Markdown 解析器识别出 HTML 片段后，渲染器只重建允许的元素、对齐、方向、折叠状态和数字属性。链接、图片复用各端的 Markdown 处理。未接入作者的脚本、样式、表单、任意属性和主题图片来源选择，`picture` 使用内层的 `img`。代码围栏中的 HTML 仍走原来的独立预览。

- 桌面正文和附件用相同的表格包装。合并单元格、没有表头、表尾或多层表头时保持表格视图，避免卡片化改变对应关系。原生 HTML 表格复制成 HTML。普通 Markdown 表格的分行复制为 `<br>`，卡片列名用空格分隔。
- [附件与远端文件提取](../../src-tauri/src/markdown_html.rs)只消费 Markdown 解析器识别出的 HTML。附件预览保留现有的地址限制。远端文件使用与普通 Markdown 相同的引用键和解析路径。
- iOS 的主阅读页使用 WebMarkdown。原生后备视图、原生问题标题和部分列表只提取可读文字及换行，不提供完整的 HTML 交互。查找命中后自动展开的行为仅用于 Markdown，独立 HTML 预览仍只搜索可见内容。单行摘要的处理见第 6 节。
- [共享样例](../../ios/Fixtures/wire-v1/markdown-html.json)涵盖连续换行、代码和转义、技术占位符、表格与折叠、链接和属性。更新共用规则后运行 `node ios/Tools/web-markdown/build-markdown-html.mjs`，iOS 的测试会核对源文件摘要。
- 本机安装版向隔离实例发送测试问题和同内容的 Markdown 附件，正文和附件里「首页」与「Home」都在同一列相隔 20 点。两处均可展开并看到完整的 `List<T>`，回答提交成功。桌面 WebKit 在 330 和 540 点宽、浅色和深色下均未发生正文横向溢出。历史表格对照在三种阅读环境、五种宽度和 13 份样例中各跑 195 次，新旧结果一致。
- iPhone 16 Pro 模拟器用本地测试消息检查折叠、展开和搜索定位，命中折叠内容后自动展开。原生解析单独测试连续换行、复制回读和技术占位符。未在实体 iPhone 上安装或发版。

## 6. 单行摘要（D118）

用户确认桌面小窗、收件箱侧栏、历史记录和手机通知遵守同一个换行规则。先把排版换行折成空格，再按原来的长度截断。列表与推送最多取 100 个 Unicode 标量，菜单栏和 Agent 待答提示取 40 个。窄屏行仍可自然折行。消息和提问谁优先展示，沿用各入口已有的规则。

| 输入 | 阅读正文 | 单行摘要 |
| --- | --- | --- |
| `首页<br>Home` | 同一单元格分两行 | 首页 Home |
| `甲<BR /><br/>乙` | 中间空一行 | 甲 乙 |
| `` `甲<br>乙` `` | 行内代码 | `甲<br>乙` |
| `\<br>` 或 `&lt;br&gt;` | 可见的换行标签 | `<br>` |
| `List<T>`、`<filename>` | 技术占位符 | `List<T>`、`<filename>` |

- 行内代码和围栏代码中的文字跳过排版处理，保留代码里的星号等符号。摘要仍按原规则合并空白、去掉表格分隔行、保留列间的竖线。这次只统一排版换行，其他 HTML 标签仍沿用原有摘要规则。
- Rust 在生成手机收件箱数据和加密通知前提取摘要。iOS 的收件箱、等待中的 Agent 和正文加载页直接显示已有摘要。远程 Mac 尚未拿到正文时，小窗与侧栏也直接显示传来的摘要，避免把代码里的 `<br>` 再次当作排版。
- [共享测试样例](../../ios/Fixtures/preview-line/cases.json)同时约束 TypeScript、Rust 和 Swift。iPhone 16 Pro 模拟器在收件箱和历史列表读取同一张测试表，两个入口都读到 `首页 Home`、`甲 乙`、`甲<br>乙` 和 `List<T>`。
- 两台 Mac 签名和版本校验通过，均已保留待处理请求和草稿完成换新。本机安装版在隔离实例验证小窗、侧栏、历史记录的摘要逐字一致。正文里「首页」和「Home」同列分行，回复提交后历史详情也保留分行。
- 通知测试使用测试配对密钥解开网关发出的加密推送，确认正文与收件箱摘要逐字相同。没有向实体手机发送 APNs 通知。

## 7. README 图片检查

2026-12-14 · R91、D125。使用仓库[英文版](../../README.md)和[中文版](../../README.zh-CN.md)的前 35 行、两个独立的 Markdown 本地图片与外网图片样例，以及含代码与 `List<T>` 的对照文本。此次检查不改变产品行为。

**文件和格式。** 两版各有横幅、窗口截图和概览图。截图有各自的浅色和深色文件。共六个文件都在。用 [Mac 现有缩略图函数](../../src-tauri/src/ios/views.rs)实测，六个文件都能解码并生成 JPEG。英文浅色版所用三张原图合计 325,376 字节，三张缩略图合计 17,338 字节。这个数字只含图片数据，不含传输开销。

| 入口 | 实测结果 |
|---|---|
| iOS 待答正文点开 README | 独立 Duo 模拟器中两版都显示图片占位，截图上方露出整段 `<source media=…>`。用安装包内的 WebMarkdown 在 WebKit 核对，两版各有三处图片占位。普通 `![simple](assets/banner.jpg)` 也失败。 |
| iOS 对照实验 | 仅给同一份渲染资源提供缩略图映射。两版各显示三张图片，单独的 Markdown 图片也能显示。外网图片仍未加载。提供两套主题图后，仍只使用 `img.src` 的浅色图，标签文字仍在。 |
| Mac 本机消息正文 | 用当前代码在 WebKit 检查生成的 DOM，三张图片都生成了交给本机图片读取器的路径。深浅主题均选择浅色图，均显示完整的 `<source>` 标记。这里核对的是解析结果。 |
| Mac 弹窗内的 Markdown 文件 | 用当前 Rust 渲染器输出 HTML 再在 WebKit 检查。三张图片的本地地址均被移除，`<source>` 被缩写成可见文字。 |

**两个原因。** [iOS 文档预览](../../ios/AskHuman/Views/Markdown/InlineFiles.swift)使用空的文件映射，普通文件链接可以在点击后向 Mac 请求。图片依赖[渲染时已知的缩略图](../../ios/AskHuman/Resources/WebMarkdown/render.js)，[文档链接接口](../../src-tauri/src/ios/gateway/asset_links.rs)明确排除了图片。桌面附件的[独立渲染器](../../src-tauri/src/attachment_markdown.rs)也会移除本地图片地址。另一个问题是[共享 HTML 处理](../../src/lib/markdownHtml.ts)和 [Rust 处理](../../src-tauri/src/markdown_html.rs)认识 `picture` 和 `img`，但会将未知的 `source` 转成可见文字。只补图不会修复主题选择，只隐藏标签也不会让图片出现。

**检查时的建议。** 只在 `picture` 内解析浅色和深色候选图，按当前外观选择一张，无法使用时回退到 `img`。避免向浏览器直接输出作者提供的 `srcset`。保留代码里的标签和技术占位符。Mac 本地文档沿用本机图片读取器。iOS 可在图片滚到可见区域时只请求项目内缩略图，点开后再按现有流程看大图。另一种做法是等用户点击才取图，浏览时不增加图片请求。两者都要检查原文版本、图像引用和目标真实路径，保留历史、外部图片和项目外文件的限制。

## 8. 项目图片与主题选图

2026-12-14 · R92、D126。用户选择两端一起修，iPhone 在图片滚到可见区域时加载缩略图，点开看大图。

- **主题。** 在 `picture` 中识别 `prefers-color-scheme: dark` 和 `light` 的单个本地候选路径。当前主题没有对应文件或加载失败时使用 `img`。没有把原始 `srcset` 交给浏览器，不处理按像素密度、屏幕宽度或格式排序的候选集。代码中的标签照原文显示。
- **Mac。** 本机正文和 Markdown 文件预览共用[图片加载逻辑](../../src/lib/markdownImages.ts)。文件预览从文档所在目录解析路径。后端检查图片真实位置是否在当前项目内，连缓存命中也要先做这项检查。点击已加载的图片，沿用文件面板和放大控件。远程 Mac 的消息不会借此读取接收方本机的图片。
- **iPhone。** 待答正文、附件入口及继续点开的项目 Markdown 共用一套预览。文档的网页与全文等高，因此用 SwiftUI 外层滚动视口确定屏幕上有哪些图片。每个图像请求引用父文档和对应的引用键。Mac 检查原文版本、真实路径和图片类型，返回现有 JPEG 缩略图。点击后通过返回的资源编号进入大图查看器，不重复解析。旧 Mac、历史和外网图片不增加自动请求。详见[按需传输](remote-inline-assets.md#document-images)。

### 实测

两台 Mac 上的守护进程和文件摘要一致。在本机运行隔离的已安装程序，深色窗口内的正文和 Markdown 附件都显示了横幅和截图。点击附件内的截图，预览面板显示 `hero-zh-dark.webp`，可以放大。桌面核对使用辅助功能树和实际点击。

在独立 iPhone Duo 模拟器上，以正文链接为唯一入口，从项目实际的英文 README 进入中文版，再逐层返回并回复。两份文档首屏各显示两张图，保持「简体中文」与 English 两个链接可用。修正了早期试运行中传输用的 URL 安全 Base64 与网页图片地址编码不一致的问题。自动化测试等待图片解码成功后才点击。iPhone Duo 真机核对了覆盖安装和启动。没有向 TestFlight 分发。

[滚动测试](../../ios/Packages/AskHumanKit/Tests/AHE2ETests/SimulatorLiveTests.swift)在 45 段文字之后放一张本地图片。下表是同一条请求的累计次数。

| 操作 | 图片查询 | 文件下载 |
|---|---:|---:|
| 只打开文档 | 0 | 1 份文档 |
| 滚到图片 | 1 次，返回缩略图 | 仍只有文档 |
| 点开图片 | 仍为 1 次 | 文档和图片各 1 份 |

在浅色和深色模式各测一次，两次都选择了对应主题的窗口配图。每次两份 README 合计下载 2 份文档，查询 4 张可见缩略图和 1 个被点击的文件链接。下方概览图和未选中的主题图均没有触发额外查询。
