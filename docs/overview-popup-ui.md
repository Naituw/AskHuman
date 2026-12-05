# Popup UI 概览

> 本文是 `docs/overview.md` 的专题补充，记录 Popup 当前实现地图；具体功能的需求与设计仍以对应 spec 为准。

## 窗口与附件交互

- 作答窗口只允许内部区域滚动：`src/index.html` 在首帧前给 `popup`／`popup-inbox` 的根节点加 `popup-window`，`styles/base.css` 对该窗口的 html／body／app 禁止外层滚动与越界回弹。正文、Sidebar 与附件预览仍使用各自的滚动区，避免连续滚轮事件将整张页面带离窗口；其它窗口不套用这条规则。

Popup 提问附件和回复图片采用同窗右侧预览，具体决策见 `docs/specs/popup-attachment-preview-panel.md`。
默认窗口紧凑，点击附件才扩展；切换不重建主区，作答、选项和当前题目状态独立保留。

- 原生窗口下限仍为 420×480。`app/popup_preview.rs` 和 `popup_preview_geometry.rs` 管理固定右侧、必要时整窗左移、受限横向分区与关闭恢复；前端 prepare 后等待绘制，再提交原生几何并异步对账。关闭恢复展开前位置，用户移动过则保持新位置；临时缩窄和展开总宽不写入主区尺寸偏好。`persist_popup_size` 继续过滤预热、收尾、最大化和迟到事件，并读取最新 rememberSize。
- 预览默认 700 宽，`channels.popup.previewWidth` 单独记忆用户的外缘 / 正常分隔线调整，遵守同一个 rememberSize 开关；空间限制或 DPI 变化造成的临时宽度不覆盖偏好。
- `useAttachments.ts` 管理列表焦点、点击激活和原文件动作；`useAttachmentPreview.ts` 管理几何意图与布局订阅；`useAttachmentContent.ts` 管理读取代次、WebView 共享的 64 MiB / 8,000 万显示像素 / 128 项内容缓存及每附件的模式、滚动和图片缩放。收起或切换请求保留各自阅读状态，终态销毁对应上下文。
- 回复缩略图由 `ComposerAttachments.vue` 的可选预览按钮接入，Popup 与历史详情启用（历史在 `HistoryDetail.vue` 里用同结构的按钮）。`useReplyImagePreview.ts` 直接显示既有回复图片数据（历史只存路径，经可选的 `resolve` 先换成显示 URL），按图片身份保存尺寸、缩放与平移；导航只覆盖所点击题目的回复图片，与提问附件互相切换但不重复展开窗口。删除当前图切到相邻图，最后一张删除后收起；没有原路径的回复图片隐藏原文件操作，不生成临时文件。
- 提问附件的双击只执行第一次单击的预览切换，忽略后续 click，不打开外部应用；单击立即响应。Markdown 的主按钮依阅读模式选择浏览器快照或原文件，列表回车继续打开原文件。`popup_preview_open_browser` 校验请求 / 索引，`attachment_browser.rs` 重新有界读取、生成快照并按 HTTPS 关联选择默认浏览器；`attachment_html.rs` 与 Quick Look 共用文档样式及 24h 临时目录。菜单动作固定且带请求归属，失败保留明确的原文件入口。规则见 `docs/specs/markdown-browser-open.md`。
- `attachment_preview.rs` 从显式 request ID 对应的待答附件按索引读取，不接受任意路径；限制字节、文本行数、图片像素与动画帧预算，后台执行并丢弃失效代次。列表缩略图另有读取与缓存预算。Markdown 与普通文本支持 UTF-8、带 BOM 的 UTF-16，无法可靠识别或超限时保留打开和文件管理器定位入口。
- 附件大图由 `attachment_preview::load_url` 注册到 `local_image.rs` 的窗口 scope，普通格式读原文件、转换格式读有界临时 PNG；前端只收 token 和成本元数据。缓存与当前显示共同管理引用，过期 / 终态 / 窗口关闭撤销，最后引用删除临时 PNG；历史继续保存原路径。列表小缩略图 Base64 保留，详见 `docs/plans/attachment-image-urls.md`。
- `AttachmentPreviewPanel.vue` 提供单行标题栏、带边框的原文切换、固定右侧操作区。Markdown 使用 `attachment_markdown.rs` 的静态受限片段；diff 使用 `attachment_diff.rs` 的共享解析模型，由 `AttachmentDiffPreview.vue` 虚拟显示行；代码与原文作为文本展示。`AttachmentImagePreview.vue` 保留动画原字节，以实际溢出决定文件拖出或平移查看，SVG 只通过隔离 img 显示。
- macOS 的 `macos_attachment_preview.rs` / `swift/AttachmentPreview.swift` 经已有 Swift 构建桥复用 Image I/O、PDFKit 与 QuickLookUI。系统图片生成有界 PNG；PDF 后台创建、保存页坐标与缩放；其他系统文档 / 媒体使用嵌入的 `QLPreviewView`，静态文档视图最多两个，媒体切换后卸载。`useNativeAttachmentPreview.ts` 同步正文矩形、遮罩与代次；命令根据请求索引和有界读取许可验证目标，原生焦点快捷键回到 Popup 业务处理。多图系统图片说明数量和完整原文件入口。范围与系统差异见规格 §5.4。
- 预览能力与 CLI / IM 的 `isImage` 分类分开：新增系统图片可在 Popup 列表显示缩略图，但发送分类沿用原有七种扩展名。ICO / TGA / PNM 只启用现有 image 的轻量 feature，无新增 codec crate；macOS 系统图片能力不承诺在 Windows / Linux 可用。
- 窗口拖拽使用主区和预览标题栏、图片周围 / 控件栏及状态背景的显式 `data-tauri-drag-region`，不覆盖按钮、正文、图片本身、滚动条或原生预览；文件拖出共用 `startDrag` 并使用原路径与有效 PNG 图标，开始前先经 `attachments_exist` 确认原文件还在，已不存在则胶囊标出、不开始拖拽并在列表下提示（弹窗与历史一致，规格 `file-attachments.md` §6）；合并窗口里拖出的自家附件可以投给窗口内**别的**请求（沿用停留切换与松手落点，来源请求自己不收，R17）。原生拖入的预览区 / 分隔线落点不进入回复附件。拖入没加成功的各种情形（没有路径、读取失败并区分没权限、落在预览区、请求不收附件、窗口忙、全部重复、部分成功）都有提示，每次拖拽的结果写进 `daemon.log` 的 `askhuman_drop` 行（不含路径），见 [`specs/popup-inbox-collapse.md`](specs/popup-inbox-collapse.md) §6.9。附件列表空格和方向键、标题栏左右键与正文滚动分别路由；输入法、查找、语音及既有发送 / 取消优先级保留。
- Popup 更多与右键共用 `popup_preview_menu`。macOS 保留完整原生菜单并将快速查看路由到当前 Popup；Windows / Linux 提供公共文件动作，定位失败显示错误。待办及其他入口继续用已有 Quick Look；它们与 Popup 共用 diff 解析和 Markdown 静态渲染，范围见 `docs/specs/diff-attachment-preview.md`。
- 历史详情共用同一块面板（规格 §10，实现见 `docs/plans/history-attachment-preview.md`）。后端 `app/attachment_owner.rs` 是预览命令的授权入口：所有者 ID 为 Popup 请求 ID 或 `history:<条目 ID>`，路径只来自后端（历史取自 `history.jsonl`，`history::attachment_files` 带文件指纹缓存），窗口标签与所有者种类必须一致。`popup_preview.rs` 每个窗口一个控制器，`Policy` 区分布局事件（`popup-preview-layout` / `history-preview-layout`）、主区下限（420 / 600）与是否记忆尺寸（历史不写任何配置，只读 Popup 的预览宽度偏好）；读取代次、原生许可与 macOS 原生预览按窗口各一份，原生回调带所有者 ID，历史窗口销毁时清空自己的那份。前端 `views/history/useHistoryPreview.ts` 是历史唯一的预览控制器（换条目先收起再切换），`popup/attachmentPanelContext.ts` 把面板与 Popup 上下文解耦；`HistoryView.vue` 编排主区 / 分隔线 / 面板，分栏回落到窗口内且主区窄于 560 时折叠条目列表。历史窗口 v1 不提供面板内查找。
- 提问正文与各题、历史正文共用 `MarkdownContent.vue`：本地图片按可见区域注册 `local_image.rs` 的窗口 / 文档 scope，再通过 `convertFileSrc(token, "askhuman-image")` 加载原文件二进制。项目相对路径使用请求项目目录，切消息或卸载时撤销 scope。`image_resource.rs` 与附件共用有界读取、尺寸和动画检查；大图、缺失或解码失败保留说明与原图入口，点击图片由系统默认应用打开。实现、预算和跨平台证据见 `docs/plans/popup-markdown-images.md` 与 `docs/investigations/base64-usage-audit.md`。

## 多请求统一作答窗口

macOS 标题栏拖动由本地 `vendor/tao` 补丁在原生 `sendEvent:` 中保留当前窗口的原始左键按下事件，
之后的 Tauri 拖动请求只能消费一次，松键或关闭后清除。它不再依赖异步 IPC 到达时的
`NSApp.currentEvent`，也不合成混用屏幕 / 窗口坐标的事件；双屏跳动的证据及回归见
[`investigations/popup-titlebar-monitor-jump.md`](investigations/popup-titlebar-monitor-jump.md)。

默认合并模式的 Daemon 派发使用 `daemon/popup_inbox.rs` / `daemon/runtime/inbox.rs` 的单一宿主，
以一次性 token 和 generation 认证共享连接；普通题、权限和 Stop 共用 `--popup-host`。
请求账本及终态仍属于 Daemon，IPC submission ACK 按 ID 区分合法提交、渠道抢答和失败。
同一终态只移除一个请求；连接故障有界重建 pending 请求，明确提示内存草稿丢失。
调用方断开（Agent 一侧出错关掉 MCP）或 daemon 停止取消一张提问卡时，宿主在移除卡片的同时读出它的内容，
写进那条取消历史记录的 `draft`（`app/popup_draft.rs`；内容不经 daemon IPC，图片落系统临时目录，宿主因此也会写历史文件）；
同会话重发同一个问题时，新卡经 `popup_draft_claim` 认领并带出，只填空着的部分，顶部有一行可关闭的提示。
用户自己取消、被别处抢答、Handoff 与独立窗口模式不走这条。规格见 [popup-draft-on-cancel.md](specs/popup-draft-on-cancel.md)。

`PopupInboxView.vue` 管理按完整项目路径分组的导航、10pt 未查看蓝点、草稿提示、同项目
下一条和固定 ID 快照的统一关闭。条目保留问题摘要主标题，下面仅一行「Agent / 会话图标 +
任务名」，以紧凑的来源关系表达可信 session 标题；权限 / Stop 在摘要前标记类型。
Daemon 首屏可传已有 Agent 标题，每次展示时异步读取当前会话名并按 request ID 补齐，
原生名称优先于缓存，读取失败保留缓存；不持续订阅改名或轮询标题，未识别时隐藏。
只有一条时用普通窗口；本轮曾展开的 Sidebar 保持到
空队列。新到达不切当前正文。首次查看或发送期间的后继准备阶段挂载 `PopupView` / `PopupContext`，后来仅隐藏，
因此每请求草稿、多题进度、回复附件、滚动、焦点/选区及阅读模式独立保留。窗口级键盘、
粘贴、拖放和原生预览只路由到当前且未被关闭层阻塞的请求；上下文/附件命令显式携带 ID。
蓝点以 2.8s 周期只改变两个实心蓝色，不改变尺寸或透明度，查看后清除；占位仍为 6pt，
不移动既有标题和来源行。减少动态效果时静态显示。
新到条目高亮覆盖层连续闪烁五次，每轮 400ms，包含亮起、停留、熄灭和间隔；
2s 后结束，选中背景与文字保持，蓝点的未查看状态独立保留。
随后由 `popup/UnreadRipple.vue` 在未查看行内绘制从蓝点向外扩散的圆形渐隐：扩散 2s、
800ms 开始渐隐 1.5s、休息 1s；柔化宽度随扩散平方从 0 增至 100px。圆形被行圆角裁切，
不改变文本或布局。真正查看后停止；屏幕外条目及隐藏文档暂停，透明休息段不逐帧绘制，
卸载时清理观察器、帧回调和定时器。减少动态效果时保留静态浅蓝背景和蓝点。

成功回答不显示成功提示或设置确认停留，直接让旧正文向上 14px 淡出 126ms、新正文
从下方 14px 淡入 174ms；完成行（及空项目组）同期收起 300ms。
标题栏与页脚位置固定。`popup/inboxTransition.ts` 管理时序和可取消等待；发送时下一条隐藏
准备，原生预览同步完才显示，最后恢复焦点、选区和草稿。输入阻塞与原生预览准备
分别控制，减少动态效果时直接切题。`app/popup_inbox.rs` 从本地提交意图与
权威终态生成成功类型，取消、外部完成和校验失败不会使用成功动画；迟到终态与新到
请求在事件入口登记，避免串行队列等待期间选中失效表单或提前清空本轮。

`popup_inbox_geometry.rs` 扩展 `popup_preview` 所有者，将 Sidebar / 主区 / 预览分配为一次
事务。优先缩预览、再缩 Sidebar、最后主区，自动几何不覆盖正常尺寸偏好；外缘和正常
分隔线调整独立记忆。macOS `popup_canvas.rs` / `swift/PopupCanvas.swift` 仅在 pane 过渡中
关闭 WebKit autoresizing，以固定 viewport 及原生窗口裁切完成展开。WebKit、PDFKit /
Quick Look 共用一个画布父视图；逐帧仅移动画布和窗口 frame，不使用截图遮罩。
过渡前先固定 DOM 的实际宽度，结束后移除离屏 reserve，再切回自适应 CSS。收件箱外壳的列
只跟事务产出的分配走，不跟「要打开 / 关闭预览」的意图走：意图在点击时就变，窗口到 commit 才
收窄，列先收会让正文在仍然很宽的窗口里铺开、缩短文档并夹住滚动位置
（`popup-request-page-verify-preview-window.mjs`）。普通外缘
缩放由 AppKit 同步改变画布/WebKit/原生预览，Rust resize 事件只对账和保存，不能异步
重设原生 frame。Sidebar 仅由分隔线改宽；预览关闭时正文吸收宽度变化，打开时预览吸收。
Sidebar / 正文分隔线固定窗口外框，在两区之间分配宽度，Preview 的宽度和屏幕位置保持；
macOS 同步调整 DOM 原点，保留同一原生 viewport。松开后将 Sidebar 宽度写入
`channels.popup.sidebarWidth`（默认 240，通常范围 180–600），遵守 rememberSize；
正常正文尺寸随分配保存，下一轮和冷启动恢复。自动受限分配不覆盖正常正文偏好。
正文 / Preview 分隔线同样使用专用内部调整路径，保持外窗、Sidebar 与响应式 viewport；
不进入展开 / 收起事务，也不等待鼠标释放。合并 / 独立模式共用最新位置合并队列，松手
保存最终有效尺寸。问题复现与验证记录见 `plans/popup-preview-divider-response.md`。
Sidebar / Preview 展开与收起的原生几何提交固定为 0ms，即时切换；固定画布交接
仍保持正文与原生附件位置，正式 Dev 窗口也不再显示慢速动画开关。
`popup_transition.rs` 负责非激活前置及最小化恢复，保留其他应用键盘焦点；托盘指定请求
允许用户显式聚焦。每轮首条从隐藏窗口出现时应用 `general.appearAnimation` 的 macOS 原生
动画，先 `orderFront:` 启动系统出现效果，再非激活前置；可见窗口的新到达只前置。
Windows 前置先调用 Tauri `show()` 同步 Tao 的可见状态，再执行原生非激活显示；仅调用
`ShowWindow` 会使后续 `hide()` 被隐藏状态缓存跳过，留下空白窗口。空队列隐藏失败记录
`popup_host / idle_hide_failed`。原生 HWND 回归入口为 `scripts/popup-visibility-regression.ps1`。
第一条不播中央气泡，后续请求在原生布局提交并前置后，由
`InboxArrivalNotice.vue` / `inboxArrival.ts` 播放中央提问气泡弹跳两次、沿勾线飞入侧栏蓝点的提醒。
中心由 Sidebar 和正文的实际 DOM 边界计算，排除右侧原生附件预览及离屏画布 reserve。
每请求独立并发播放，落位后高亮一次并启动已有未读扩散；查看或终态会取消对应动效。
只在启动时滚动 Sidebar 使目标可见，飞行期间不再次抢滚动；动效层透过鼠标，位于关闭
确认层下方。换题期间的新到达在换题结束后一起播放。减少动态效果时保留静态未读提示。
提示音继续合并短时突发。生产路径已移除 WindowServer 整窗缩放；旧 `popup_pulse.rs`
仅供缩放回归样例引用。完整时序及生命周期见 `specs/popup-arrival-envelope.md`。

GUI Host 保留独立的设置/历史/托盘职责；空宿主不保活 Daemon，沿用 popupPrewarm 控制
空队列后的待命/退出。共享宿主与 GUI Host 的启动统一走
`daemon/spawn.rs::spawn_and_reap`；Unix 在启动前分配等待线程，子进程退出后异步回收。
独立窗口模式已于 2026-12-05 软下线（见 `docs/specs/popup-window-mode-sunset.md`）：所有新请求和预热一律走共享 Popup Host，设置页已隐藏切换开关与搜索项；仅对旧配置仍为 `channels.popup.windowMode=independent` 的用户在「通用 → 弹窗行为」顶部展示一次性提示，点「知道了」后清除该字段。热更新期间已在途的旧独立窗口及草稿暂保留收尾通路。当前规格与实施记录见 `docs/specs/popup-request-inbox.md`、
`docs/plans/popup-request-inbox.md`；旧级联记录见 `docs/plans/popup-focus-arbitration.md`。

共享宿主收到 `ConfigChanged` 时先同步原生窗口主题与材质，再发 `settings-updated`，
使在途窗口的原生背景和前端颜色一致；切换主题不重建正文或清除草稿。

内部布局失效 `preview geometry changed` 不透传为用户提示；具体阶段记录到既有
`daemon.log` 的 `popup_geometry` 事件，不额外重排窗口。成功切题和本轮结束清除旧队列
错误，取消失败仍保留在关闭确认内。规则见合并窗口规格 §19。

Message、题干及 Confirm 的 Markdown 链接共用 `lib/markdownLinks.ts`，读取原始 `href`
而不是 WebView 解析后的应用资源 URL。本地文件引用剥离行号 / 列号和片段，解码路径，
相对路径以该请求的项目目录为基准；缺少项目或不支持的链接保持原界面。有附件预览面板的窗口
（Popup 的 Message / 题干与历史详情）里，本地文件链接与本地图片单击在右侧面板预览，⌘ / Ctrl+单击经
`open_path` 交给系统默认程序，右键弹出附件同一菜单，预览期间链接带选中态：用户点击的路径由
`popup_preview_link` 登记为所有者的附件之后的“链接文件”，共用 (所有者, 索引) 命令，面板里的 Markdown
文件中的本地链接在面板内继续打开（规格 `popup-file-links.md`）。Confirm、更新说明与 Agent 控制台没有面板，
链接仍经 `open_path` 直接交给系统。Popup 建窗时注入 `popup_navigation.js`，在主文档捕获阶段取消链接
的默认 click / auxclick 导航，继续让正文处理器打开目标，不影响 Mermaid sandbox 子帧。
合并与独立模式使用相同保护，避免链接替换整个作答页面及丢失草稿；规则见规格 §20。
`popup_navigation.rs` 在 WebView 原生导航层再校验完整初始文档 URL（保留 view / effect 查询参数），
拒绝本地路径的 SPA 回退、其他页面与新窗口请求；允许原文档片段和 Mermaid sandbox 文档。
被拦截动作只记录固定 `popup_navigation / blocked` 日志，不记录链接路径。DOM 点击仍负责预览或系统打开。

## 系统结束会话

macOS 的系统关机、重启与注销由 `swift/SessionEnd.swift` 的 workspace 通知和 Quit Apple Event 原因识别。
`app/session_exit.rs` 在 GUI 退出前对当前实例发送限时的 force stop，daemon 在确认停止前提交 closing 状态。
宿主创建与断连恢复均检查该状态，系统退出期间取消在途请求并静默退出。
普通宿主故障继续使用有界重建。行为约定见 [合并作答窗口](specs/popup-request-inbox.md#51-系统结束会话)。

## 稍后回答与小窗

合并窗口里可把一条请求标记为「稍后回答」：只是本轮内存里的显示标记，不回答、不取消，仍可浏览和作答，一轮结束即清。
**所有待答请求都被标记时**，整窗缩成只有 Sidebar 列表的小窗（标题「待答 N」，跟随置顶设置，以左上角为锚、可拖动）；
只要有一条没标记的请求（含新到达的），窗口就是展开的；展开后无待答主要请求时的窗口叫 peek，用户离开 AskHuman 后会缩回小窗。
需求决策 C1–C46 与规则 R1–R16 见 `specs/popup-inbox-collapse.md`，实施与验证记录见 `plans/popup-inbox-collapse.md` §8，
Windows / Linux 的实机补验清单见 `PROGRESS.md`。

- **模型与流程**：`popup/inboxCollapse.ts` 是不依赖 Vue / Tauri 的纯决策（标记 / 取消 / 浏览 / 答完跳转 / 收窗，给出
  `collapse` / `expand` / `switch` / `mini-resize` 之一；从小窗展开的默认目标是最后打开的 → 第一条未查看 → 列表第一条）。
  `PopupInboxView.vue` 把结果落到窗口：所有会改窗口形态的动作进同一条串行队列（`enqueue`：`shrink` / `select` / `peekShrink` /
  `collapseOnLeave`），沿用布局事务 `popup_inbox_layout → popup_inbox_commit(animation) → popup_inbox_finish`。
  `popup/InboxSidebar.vue` 兼作小窗列表；小窗尺寸（宽 = Sidebar 宽，高 = 前 3 行，其余滚动）由 `popup/inboxMini.ts::measureMini`
  从真实列表量出，不写入窗口尺寸偏好。单请求没有 Sidebar 列：缩小前先把列表隐藏摆放出来量尺寸，展开后让它淡出（`loneList`）。
- **窗口事务**：`popup_inbox_geometry.rs` 的 `Allocation.collapsed` 表示窗口是小窗（宽度与 `main_height` 仍描述页面保持排好的展开布局，
  只有 `frame` 变小）；`Geometry.drift` 抵消「以小窗为锚展开」造成的正文位移，加上小窗被拖动后的 `moved` / `reset`，保证下一轮窗口位置不漂移；
  `ignores_resize()` 让小窗的 resize 事件不进尺寸偏好。
  macOS 由 `popup_canvas.rs` → `swift/PopupCollapse.swift` 的显示链路逐帧动画窗口 frame 与固定画布，页面同时交叉淡化列表与正文
  （`--ms` 驱动，减少动态效果时即时）。运行按时间结束而不依赖最后一帧：显示器不出帧（休眠、锁屏）时 display link 一个 tick 都不来，
  由截止时间（时长 + 250ms）放置最终帧并报告（根因与验证见 spec §6.12，`scripts/popup-collapse-stall-check.sh`）。Windows / Linux 没有固定画布，由 `popup_canvas::instant` 立即改尺寸与位置（缩小先降最小
  尺寸、变形后禁用缩放边缘，展开相反），页面是 CSS grid，单请求的列表绝对定位、不占网格列；这条路径在 macOS 上也被编译，
  但尚未在真实的 Windows / Linux 上验证。
- **激活与切走缩回**：「用户在 AskHuman」是进程级状态。macOS 由 `popup_activation.rs` + `swift/PopupActivation.swift` 观察
  `NSApplication` 的激活通知，命令 `popup_app_active` 给起始值、事件 `popup-app-active` 推变化；Windows / Linux 用 popup 窗口的
  `Focused` 事件。页面对离开留 200ms 抖动保护；没有待答请求、有主要请求、窗口已是小窗、拖拽进行中都不触发缩回。
  一轮结束后窗口隐藏引起的失活不再折叠空队列；新一轮首条请求始终恢复展开状态。
- **拖入文件**：`popup/useInboxDrop.ts` 注册一个窗口级 `onDragDropEvent`（inbox 下 `usePopupCore` 不再自己监听），事件在
  `inboxDrop.ts::serialDrag` 里串行并合并。小窗上停留 500ms 展开到指针下那一行的请求（否则默认目标），展开后停留 250ms 切到另一行，
  Sidebar 列表与正文靠近上下边缘 56px 内自动滚动；松手落到指针下的请求，纵向布局落到指针下的题卡、顺序布局落当前题。
  拖拽打开的窗口在没有主要请求时，拖走 600ms 后缩回。常量集中在 `inboxDrop.ts` 的 `DRAG`；落点换算（macOS 固定画布要修正 y，
  Windows 是物理像素、GTK 是 CSS 像素）在 `dropPoints`。失败提示与 `askhuman_drop` 日志见 spec §6.9。
  macOS 上 wry 在 `draggingEntered:` 里就读文件列表，AskHuman 此时不是前台的话系统会拒绝之后的读取，所以
  `popup_drag_front.rs` + `swift/PopupDragFront.swift` 给 popup 的 web view 的三个拖拽方法加了钩子：带文件的拖拽进入时先取前台、
  拖走不松手则把前台还给原来的应用、松手则留在前台；根因与验证见 spec §6.10。
- **测试与原型**：模型与拖放表驱动测试在 `inboxCollapse.test.ts` / `inboxDrop.test.ts`，页面流程在
  `PopupInboxView.{collapse,later,leave,drop,mini,columns}.test.ts`。jsdom 不按选择器权重排序规则，依赖层叠结果的 CSS 用
  `popup/cssCascade.testkit.ts` 的最小层叠解析器测（`InboxSidebar.undo.test.ts`、`PopupInboxView.columns.test.ts`）。
  独立原型 `swift/prototype/PopupCollapseVerify.swift` + `examples/popup_collapse_demo.rs`（feature `collapse-prototype`，
  `./scripts/popup-collapse-demo.sh` 运行，不进产品构建）保留作动画与几何的行为参照：`--auto`（367 项）与 `--auto-controls`（18 项）
  静默运行、不取焦点；`--focus`、`--burst`、`--video` 和交互模式会取走键盘焦点，运行前先问用户（spec C26）。

## 来源标题与上下文

来源名（弹窗标题与渠道消息头共用）的解析优先级为 **自定义环境变量 `ASKHUMAN_ENV_SOURCE_NAME` > 探测到的发起 Agent 展示名（Claude Code/Codex/Cursor/Grok）> 默认「the Loop」**。后端入口为 `models::source_name_for_agent`；MCP 模式无法从 env 判断家族时先回退默认名称，再由 daemon 异步进程树解析补齐 Agent。

当探测到 Agent 且未定制来源名时，`PopupView` 按 `popup.messageFrom/questionFrom` 的 `{source}` 占位把文案拆成前后两段，将 Agent 与 workspace 胶囊内联在标题中。未探测到 Agent 时仍显示默认来源；设置了自定义来源名时，标题使用自定义文本，胶囊继续作为上下文显示。窄窗下优先保留 Agent 名，再依次收缩项目名、标题前缀与后缀。

`.brand-time` 显示提问创建时刻的相对时间，满 24 小时后转绝对时间，hover 显示精确时间。时间锚点由 daemon `RequestRegistry::create()` 记录，经 `ShowPayload.created_at_ms` 和 `PopupInit.createdAtMs` 送到前端；缺少旧协议字段时以弹窗构造时刻兜底。

- **Agent badge**：来自按请求 ID 获取的 PopupContext。若 `PopupInit.agentTerminal` 表明对应终端可激活，badge 可调用 `focus_agent_terminal(agentPid)` 聚焦 Agent 终端。
- **Agent Window 入口**：daemon 仅在调用方 `(agent_kind, agent_session_id)` 精确命中活动
  `AgentRegistry` 记录时下发 `agentConsoleSessionId`；五家 Agent 共用同一门控，不按 pid / cwd
  模糊猜测。顶栏右侧据此显示快捷按钮，经 GUI Host 打开全局唯一 Agent Window 并定位该 session，
  Popup 本身保持等待。置顶 Popup 场景下目标窗口临时使用同级置顶，避免开在其后方。
- **workspace badge**：来自按请求 ID 获取的 PopupContext.project（git 根或 cwd），显示目录名、hover 展示完整路径，点击通过 `open_path` 在文件管理器打开。

Agent 会话标题显示在作答区的标题位置：macOS 在标题栏（`PopupNavbar.vue` 里红绿灯旁的 `.session-strip`，
绝对定位、不占高度），Windows / Linux 写进原生窗口标题（页面经 `popup_set_session_title` 上报，
`app/popup_title.rs` 合成 `<标题> — AskHuman`）。不增加常驻标题行，也不预留高度。原生名称来源与缓存刷新规则、
决策见 `docs/specs/popup-session-info.md`；Agent / 项目胶囊的悬浮信息见下文「来源胶囊悬浮卡」。

这些字段通过 `PopupInit{project, projectName, agentKind, agentPid, agentConsoleSessionId, agentSessionId, agentSessionTitle}` 上送；
终端类型在首屏后由 `popup_agent_terminal` 异步解析；预热 Popup 的上下文读取边界另见
`docs/specs/popup-prewarm.md`。

普通 IM Message / Question 卡通过独立的每请求 `ConversationOrigin` 复用相同 source / Agent / 项目，项目
显示 basename，标题规则与 MCP 最多 200ms 的 IM-only 解析等待见
`docs/specs/im-request-origin.md`。结构化确认卡不走这套标题。

## Mermaid 图表

本地 Agent 内容中的显式 ```` ```mermaid ```` fenced code block 会渐进增强为图表，覆盖 Popup 的
Message / Question、回复历史详情以及 Agent 控制台的 Watch / 完整会话；Permission Confirm、产品更新
日志与四个 IM 渠道仍展示原始代码，不执行远程渲染。各入口共用 `MarkdownContent.vue`，普通 Markdown
或没有 Mermaid fence 时不会加载完整 Mermaid 实现；完整会话还用 IntersectionObserver 只调度可见区
附近的内容。

Markdown 提问附件的同窗预览也识别显式 Mermaid fence：`attachment_markdown.rs` 只增加内部标记，
`AttachmentMarkdownContent.vue` 在保留后端 HTML / URL 限制的基础上增强图表，不重新解析附件文本。
浏览器快照仅在有图表时携带自包含的本地经典脚本，按 nonce 精确允许产品脚本；普通快照仍禁用脚本。
两者共用 `attachmentMermaid.ts` 的源码切换与布局，并复用同一个 Mermaid adapter、安全清洗及资源上限。
浏览器按系统外观重绘，离线运行；旧系统 Quick Look 不在这一增强入口内。详见
`docs/plans/attachment-mermaid-rendering.md`。

每个 Markdown body 最多渲染 10 张图，单图源文最多 40,000 字符，并锁定 `maxEdges=400`。源码先于
图表可用；单图可复制源码、切换图表 / 源码，加载、语法、清洗或资源限制失败只让该图回退到代码块。
图表读取所在 Markdown 容器的实际正文字号，随 light / dark / system 有效主题重绘。宽图优先缩到
可用宽度，但以 12px 可见字号为缩放下限；达到下限仍放不下时才在自身容器横向滚动，窗口改变宽度
会重新计算。渲染采用 Mermaid sandbox 后再解码并 fail-closed 验证 SVG，以自有 CSP 和
`sandbox=""` 的无权限 iframe 重新封装；HTML label、回调、
外部链接与远程资源都不启用。

## 超宽代码块、文本块与表格（`docs/specs/wide-markdown-blocks.md`）

- 共享 Markdown 正文（Popup、历史详情、Confirm、设置更新说明、Agent 控制台、Markdown 附件预览）通过 `lib/wideBlocks.ts` 与 `lib/inlineWideBlocks.ts` 提供原位增强：纯文本 / 文档引用类围栏块（非盒绘、目录树、ASCII 框或 CJK/多列对齐表）默认开启软换行，其余代码与框图保持对齐；仅在溢出或触发自动换行时显示按需素色顶栏（无彩色指示标签，所有控件带 `data-find-skip` 以保持附注坐标不变），未溢出块维持原极简外观。
- 表格改为外层 `.table-scroll` 横向滚动、单元格 `68–240px` 宽限与长路径断词，溢出且 ≥3 列且首列 ≤35% 时启用固定首列；「卡片视图」采用纯 CSS + `data-col-label` 伪元素变形（零 DOM 复制，与附注和页内查找坐标完全一致），零数据行表格隐藏卡片切换；页内查找在卡片态命中 `thead` 时显露表头，并在横滚时避让固定首列与粘性表头。
- 在具备右侧预览栏的窗口（Popup 与历史详情）中，代码块、表格与 Mermaid 图表的「展开（`⤢`）」直接复用 `AttachmentPreviewPanel`（`inlineBlock` 项，不触发后端 `popup_preview_read`），沿用既有 `channels.popup.previewWidth`（默认 `700px`、历史只读）、返回栈（含滚动与缩放状态保留）、左侧 `.is-active` 联动与 Esc 关窗聚焦恢复；展开视图只读可复制（Popup 内支持 `⌘F` 查找），写附注仍留在原正文。

## 多问题纵向模式

设计见 `docs/specs/multi-question-vertical.md`，实现计划见 `docs/plans/multi-question-vertical.md`。该模式由 `experimental.verticalQuestions` 控制，出厂默认开启（设置「通用」Tab 可关），仅在开启且问题数大于 1 时生效；关闭时保留一次一题的左右切换。

纵向模式由 `PopupView` 同时渲染所有题卡。scroll-spy `current` 表示视口题，统一动作目标为 `actionQ = focusedQ ?? current`：textarea 仍聚焦时，被动滚动不会改变快捷键、选项角标、语音或页脚导航的题目归属；失焦后才交回视口题。`⌘1–9` 选择动作题后会把该题滚回可见，显式点击另一题选项或导航才 blur 旧编辑器并移交上下文。若聚焦题卡完全滚出内容视口且未固定，则焦点与 owner 一并结束；固定判定先执行，部分可见或已固定的编辑器不受影响。程序化导航期间有短暂锁定避免抖动，composer-only 几何测量不能触发 scroll-spy。每题用 visited 状态跟踪是否看过，最后一题可见后才显示发送按钮。选项、文本、图片和回复文件均按题目索引保存；拖放图片按原生落点归属题卡（悬停期间高亮目标卡；落点坐标 macOS/Linux 为 CSS 像素、Windows 为物理像素，两种解释互为兜底），粘贴图片归当前聚焦题。单题不启用这些纵向模式样式与状态。

## 回看时固定答案编辑器

普通问答的单题、顺序多题和纵向多题共用 `AnswerComposer.vue`。纵向题卡的折叠空态与聚焦空态保持和单行预设答案相同的紧凑高度，未聚焦时 hover 也沿用预设答案的高亮底色。空白聚焦态的语音 / 图片按钮同行靠右；出现第一个字符后，文字区恢复整行宽度，按钮移到输入框内部的下一行，后续多行只增长文字区。输入自增高不在 live textarea 上经过 `height:auto`：普通输入先用 live scrollHeight 快速排除无需增长的情况，疑似增长与删除 / undo 等缩短路径均使用固定定位的隐藏镜像确认内容高度后才写最终高度，避免 Wayland / WebKitGTK 的边框尺寸误差逐次累加，避免 WebKit 因临时塌缩反复锚定 `.content`。focus ring 由非滚动的 `.input-wrap::after` 按 `:focus-within` 绘制，避免 WebKit 在聚焦 textarea 增高时只重绘阴影的局部脏区。blur 时已展开输入框保留输入阶段测得的高度，只有确实折叠时才清除内联高度，避免 WebKit 滚动锚定在点击期间移动题卡。最后一个选项到输入框的布局间距等于选项间距加 focus-ring 宽度，使激活后的可见间距仍与答案之间一致。单题 / 顺序模式上屏时只有 textarea home 在 `.content` 内至少可见 50% 才自动 focus；不足时保持未激活，后来滚入视口也不追补自动 focus。textarea 获得焦点后成为最近激活的编辑器；它仍有实际 focus，具备“用户手动激活过”或“曾完整显示”任一资格，并在激活后发生向上滚动时，原输入位置落到 `.content` 视口下方会把同一个编辑器 DOM 通过 Teleport 移到 `.content` 与 footer 之间的底部固定区。点击一个已被底边裁切的输入框本身不立即固定；弹出时的自动聚焦、异步布局或 resize 也不会自行触发固定。未固定前先失焦再滚动不会固定；已经固定后 blur 不清除编辑器归属，因此选择或复制 Message 文字不会让固定区消失。高输入框的固定与回位都按固定态可见高度投影：向上回看时先由内容区底边逐步裁切到约 120px 再停靠，向下时在原位能承接这段高度后回位并继续逐步露出，从而避免 `240px ↔ 120px` 引起顶部与预设答案间距跳变。

固定判定与小幅滞回在 `composerDock.ts`，owner、占位高度、ResizeObserver、焦点 / 选区和输入法组合态保护在 `usePopupCore.ts`，固定区外壳由 `ComposerDock.vue` 提供。合并窗口会在同一文档里同时挂载多份 `PopupView`，各自带一个固定区，所以 Teleport 目标 id 按实例唯一（`composerDockTargetId`），不能共用固定 id，否则 `querySelector` 会把编辑器送进文档里第一个、可能已被隐藏的固定区；Teleport 之后若编辑器没落进本实例的固定区，就回退为内联编辑器并不再重试。纵向多题的 composer owner 与 scroll-spy `current` 解耦；固定区显示 `Question i/n` 并可回到原题。固定编辑器仍有焦点时，统一动作目标留在该题：`⌘↵` 跳过题卡 reveal-first，`⌘1–9` 选择后将题卡滚回可见，显式跨题动作才结束旧焦点。完整行为见 `docs/specs/popup-pinned-composer.md`，实施记录见 `docs/plans/popup-pinned-composer.md`。

## 页内查找（⌘F / Ctrl+F）

规格见 `docs/specs/popup-find.md` 与 `docs/specs/popup-find-scopes.md`。⌘F（Windows/Linux 为 Ctrl+F）
按最近主动操作的区域选择「提问 / 当前附件」，搜索条在该区域标题栏下占位展开；附件标题栏也有
查找图标。同一时刻只有一条搜索条，共享关键词与 Aa，切范围清另一范围高亮。提问范围搜索共享
Message、题干、预设选项、附件名和 Confirm 详情/选项，排除答案草稿；顺序多题跨题定位。渲染后的
Mermaid 图按可见 label 作为一个原子命中并高亮整张图，不修改 sandbox 内 SVG；切到单图源码后
恢复普通文本逐次匹配。附件搜索当前模式的 Markdown、文本/代码、完整虚拟 diff，以及 macOS PDF
可提取文字；不支持和无文字状态明确提示并保留原文件入口。Esc 结束会话并清除高亮。

`usePopupFind` 管理每请求会话和路由，`FindBar` 共用控件，`lib/findInDom` 处理 DOM 高亮；
`useAttachmentFind` 适配正文、diff 模型及带请求/附件/查询代次的 macOS PDFKit 桥。切附件定位首个
命中；切模式、重渲染、顺序切题挂载和请求恢复只重画高亮，不主动滚动或抢焦点。纵向模式
scroll-spy 改写当前题也不视为内容变化（spec F13）。原生正文布局避让搜索条且保持 PDF 阅读位置。

## 推荐选项

规格见 `docs/specs/recommended-option.md`。`-o!` / `--option!` 与普通选项语义相同，只增加“AI 推荐”标记；一题可有多个推荐项，但不会自动预选。Popup 与历史详情显示绿色推荐 badge，IM 渠道显示本地化推荐前缀；无论展示怎样变化，提交值始终恢复为原始选项文本。

## 来源胶囊悬浮卡

`SourcePopover.vue` 为 Agent / 项目胶囊各提供一张 100ms 悬浮卡，也支持 Tab 聚焦、移入操作、复制与 Esc；
WebKit 载入页面时给第一个控件的初始焦点和程序性聚焦不算用户意图，不会打开卡片。
Agent 展示完整原生标题、Session ID 及可靠的模型 / 上下文；项目展示稳定路径、不同调用目录及 Git 摘要。
终端动作只接受本请求的已知目录。浮层不占常驻高度；每次打开按需读取，短缓存、无轮询、跨请求失效。
完整决策与来源边界见 `specs/popup-session-info.md`。

## 页内待办清单（选 / 完成 / 删除 / 添加）

规格 `docs/specs/todo-list-actions.md`（取代 `todo-quick-add.md` 的顶栏浮层），设计期的浏览器原型 `src/prototype/popup-todo-actions*.html`（已被产品实现取代，见 `docs/development.md`）。请求页里出现项目待办的三个地方——普通提问的折叠「待办」区（`TodoSection.vue`）、What's next 与 Stop 确认卡里的 TODO 选项行（`QuestionCards.vue` / `SequentialPane.vue`）——共用同一套动作；权限 / 出错确认卡没有页内清单。

- **组件与状态**：`TodoRowActions.vue`（行尾 ✓ ✕，三处共用；完成中变「撤销」，删除第一下变红色「确认删除」）、`TodoAddRow.vue`（虚线「＋ 添加待办」行 ↔ 多行输入行）、`useTodoActions.ts`（接进 `usePopupCore.ts`）：`completeTodo`（乐观划线，`COMPLETE_GRACE_MS = 1000` 内可撤销，之后 `todos_complete` 并重读）、`removeTodo`（`todos_remove`，两步确认、点别处取消）、`submitTodoAdd`（`todos_add`，成功后输入行保持打开并清空、新行高亮 1.2 秒并滚入可见，落在可见范围外时写「已添加，排在第 N 位」）。完成 / 删除同时取消该条的选中（`unpick`），关窗或换请求前 `flushTodoCompletes` 把还在宽限期的完成提交掉。
- **实时队列选项**：`liveTodoOptions = whatsNext || todoQueue`（`todoQueue` 由 Daemon 对 Stop 确认且有项目的请求置上，旧 daemon 没有这个字段）。这类请求的待办不是生成时的快照，而是随 `todos-updated` 刷新的实时选项（`whatsNextTodos.ts::refreshWhatsNextTodos`：What's next 的排布是「建议、待办、结束项」，Stop 是「待办、继续对话、结束对话」，上限：What's next 整个选项列表 `MAX_WHATS_NEXT_OPTIONS = 10`，Stop 的待办 `MAX_STOP_TODOS = 10`，超出的写在问题文字末尾），选中以原文 + id 提交；这类请求不渲染折叠区。添加行的位置由 `addRowPosition` 定（最后一条待办之后、静态选项之前，0 条也在）。
- **空入口**：折叠区的显示条件不再要求有待办（`todoSectionVisible`）；0 条时只渲染一个「＋ 添加待办」药丸，加第一条后展开区并让输入行保持打开。
- **键盘**（`handleTodoKeydown`，在 `onKeydown` 里排在附注与快捷回复菜单之后、页内查找之前）：⌘T / Ctrl+T = 添加待办（当前面板有页内清单 → 展开并聚焦添加行；没有 → 打开待办窗口；已在输入行里则不做事；查找条打开或语音快捷键占用 ⌘T 时让路）；添加输入行聚焦时 Enter 家族按「发送快捷键」设置添加或换行、Esc 只收输入行，输入法组词中一律放行，所以它们不会漏到「提交答案 / 关窗」；✓ ✕ 与添加行上的裸 Enter 只按下那个按钮。输入行 `@paste.stop`（全局粘贴监听会把剪贴板里的图片收进答案，这里只收文字）。
- **顶栏按钮**：`PopupNavbar.vue` 的项目待办按钮直接 `openTodosWindow()`（预选当前项目；请求无项目则不预选），不再有浮层。

## 快捷回复菜单、待发指令与升级提示

规格 `docs/specs/special-replies.md`（D17–D21、D27），计划与验证见 `docs/plans/special-replies.md`，浏览器原型 `src/prototype/popup-reply-menu.html`。页脚「快捷回复」按钮（发送左边，一个弹窗一个，不挂在某一题上）只出现在 Agent 自己的提问弹窗（含 What's next）；Stop 确认、出错卡、Codex 原生问题与开发中继带 `AskRequest.quick_reply = false`，权限与确认卡的页脚本来没有这个按钮（N10）。

- **组件与状态**：`QuickReplyMenu.vue` 画按钮与菜单，`ArmedDirectiveBar.vue` 画输入区上方的待发条，`EscalatedNotice.vue` 画升级提示条；全部状态与键盘规则在组合式函数 `useQuickReply.ts`（接进 `usePopupCore.ts`），`popup.css` 里是 `.qr-*` 样式。菜单自上而下是：预设（每行一句，右侧数字角标）、离开模式 / 不再使用 AskHuman 两个指令（升级题上的第一条换成「结束离开模式」）、底部「管理快捷回复…」（`openSettings("general#quick-replies")`，设置窗口滚到该卡并高亮）。
- **预设**（D18、D27）：来自请求自带的 `AskRequest.quickReplies`（Daemon 在建请求时解好，What's next、严格选择与没有菜单的卡片为空；前端对这两种还会再挡一次）。点一行或按数字键（1–9，第 10 条是 0）直接发送：`collectAnswers(presetText)` 把**还没有答案的题**（没选项、没文字、没有挑待办）的 `userInput` 填成这句，已答的题保持原样；所有题都已作答时预设置灰（照常列出但不可选，箭头键跳过它们，头部提示改成「每个问题都已作答」）。头部右侧的提示在多题时写明有几题会得到同一句回复。`submit()` 保持无参（模板里直接绑 `@click`，参数会变成事件对象），预设走 `submitWith(presetText)`，提交载荷与普通回答完全一样、`directive` 照常带上，所以 Agent 收到的是普通回答。
- **指令先待发再生效**（D19）：选了「离开模式…」或「不再使用…」只会把 `armedDirective` 放到待发条里；离开模式带范围下拉（所有 Agent / 仅此会话）与备注，不再使用固定为本会话；主按钮变成「发送并开启离开模式 / 发送并停用 AskHuman」（英文 “Send and go away” / “Send and turn off”，更长的措辞会把 560pt 宽默认窗口的页脚挤成两行），纯选择题也能不选就发（`canSubmit` 在待发时恒为真）；× 撤销。待发时页脚收成「取消 / 稍后回答 / 快捷回复 / 发送并…」，多题的上一个 / 下一个临时收起。指令随 `submit_popup` 的 `directive { kind, scope, note }` 交给 Daemon，在回答被接受之后才应用。
- **升级提示条**（D21）：`AskRequest.escalated`（`asked` / `repeated` / `requested`）非空时，导航栏下面出现一条说明它为什么在离开模式里仍然送达，并带「结束离开模式」（Tauri 命令 `away_end`，失败时保留提示条并显示原因）。
- **菜单的摆放**：菜单宽 336pt、右对齐按钮；多题时页脚的「上一题 / 下一题 / 发送」会把按钮挤到偏左，菜单打开后 `QuickReplyMenu.vue` 量一次自己的左边缘，超出窗口就整体右移（`translateX`，留 12px 边距）；一条预设最多显示两行（超出省略），菜单高度不超过窗口（`max-height: calc(100vh - 84px)`，超出在菜单内滚动，键盘移动高亮行时跟着滚）；头部标题不换行，提示文案要短（「点击即发送 · 未作答的 N 题同样回复」）。出厂预设的英文也按「一行放得下」写。
- **键盘**：⌘K / Ctrl+K 开关菜单（列为保留键，`shortcut.ts::shortcutConflict` 对自定义语音快捷键报冲突）；菜单打开期间对键盘是模态的——除 ⌘W 外，回答区自己的 Enter / Esc、⌘数字、⌘T 都不会穿透，只有数字键、↑↓、回车和 Esc 归菜单；Esc 只关菜单并把焦点还给原处；它先于待办清单的按键处理（⌘T、添加行里的 Enter / Esc），所以菜单开着时 ⌘T 不响应。

设置里的「快捷回复」卡（`settings/QuickRepliesCard.vue`，General 页，元素 id `quick-replies`）编辑 `general.quickReplies`：每行一个输入框（失焦保存，清空即删除），左侧把手拖动或在把手上按 ↑ / ↓ 排序，右侧叉号删除；最多 10 条，「恢复默认」把配置写回 `null`；没编辑过时显示出厂 5 条（`quick_reply_defaults` 命令按界面语言取），第一次编辑就把它们存成用户自己的列表。

## 消息附注

规格 `docs/specs/message-annotations.md`（D10–D16、N4–N8），计划与验证记录 `docs/plans/message-annotations.md`，浏览器原型 `src/prototype/popup-annotations.html`。选中 Message 里的文字就能就地写一条附注，提交回答时附注连同被选原文交给 Agent（Agent 一侧是 `[user_annotations]` 区块，见 `docs/specs/strict-choice-and-structured-output.md`）。附注不是回答：不占「已回答 N/M」，只写附注也能发送，不加任何提示。

- **哪些文字可附注**：`usePopupCore.ts::annotationTarget`——请求不是 `annotatable`（Daemon 在建请求时定：`quick_reply && !select_only`，所以 Stop 确认、出错卡、Codex 原生问题、开发中继、严格选择都没有；**留言（`isNote`）例外，不看 `annotatable`**：Daemon 从不给留言标它，免得不认识留言的旧弹窗在回退形态上写附注，留言能不能写由回复模式定）或是确认卡 → 没有；Message 有文字 → Message 正文；没有 Message 文字（附在 Message 上的文件不算，2026-11-16 起）且恰好一个问题、不是 What's next → 那个问题的题干（命令行 `AskHuman "长文" -o A -o B` 就是这一形态）。这一形态的版面：没有附件时题干本来就在最上面、不带「Question」小标题，版面不动；带附件时 `usePopupCore.ts::questionAsMessage` 为真，题干当作 Message——`MessageSection.vue` 在 Message 文字的位置画它，附件紧随其后，`SequentialPane.vue` 不再画题干也没有小标题，选项与回复框在最下，窗口标题仍是「Message from …」，⌘F 的访问顺序跟着屏幕走（`usePopupFind.ts`）。其余（多题、题目与 Message 并存时的题干、选项、附件、代码块的复制按钮、Mermaid 图里的文字）没有附注。可附注的元素带 `data-annotation-root`（`MessageSection.vue` 里渲染 Markdown 与纯文本的元素，包括 `questionAsMessage` 时画题干的两个；`SequentialPane.vue` 里没有附件时单题题干的两个元素）。
- **引擎** `src/lib/annotations.ts`：纯 TypeScript，不依赖 Vue，也不 import 别的模块，手机的 Message 网页共用同一份（`ios/AskHuman/Resources/WebMarkdown/annotations.js` 是它的打包产物，`ios/Tools/web-markdown/build-annotations.sh` 生成，`annotations.bundle.test.ts` 比对文件头里的哈希，源码改了不重打包就失败）。坐标系 = 附注根下「未被跳过的文本节点依次拼接」，块与块之间补一个虚拟换行；**跳过的是静态清单**（`script, style, textarea, input, button, svg, iframe, .mermaid-block`），不沿用页内查找随 Mermaid 状态变化的动态跳过，所以 Mermaid 渲染完成或切换源码都不改变坐标系。选区 → `{start, end, quote}`（原文换行与连续空白压成一个空格、≤ 2000 字、选区必须完全落在根里；三击选一段时 WebKit 把终点放在下一个块开头，引擎把紧邻根边缘、中间没有文字的端点收回根内）；高亮用 `<mark data-annotation-id>` 包裹，编号小圆点是 CSS 伪元素，不引入文本节点；每次重绘先清再画、按 `{start, end, quote}` 校验，对不上就在文中就近找原文，找不到标「找不到原文位置」（不高亮，清单里仍在，提交照常发出）。只用 Safari 13 就有的运行时 API。
- **状态** `useAnnotations.ts`（`usePopupCore` 为每个请求创建一份；收件箱里每个请求一个 `usePopupCore` 实例，自然隔离）：`notes`（按位置排序、未定位的排最后，每次新增 / 删除后重排编号，N3）、`pending`、`editor`、`listOpen`；上限 20 条、每条 ≤ 2000 字（Daemon 汇聚点会再清洗一次，`Coordinator::try_submit`）。`collectAnswers` 的提交载荷带 `annotations: [{quote, note}]`（`PopupSubmission.annotations`，已按位置排好）；「已有回答」的判断（取消 / ⌘W / 关窗的二次确认、共享窗口的未答标记）改为 `hasAnyAnswer || notes.length > 0`，但「已回答 N/M」与发送按钮的条件不变（N8）。取消 = 丢弃附注。
- **界面**：`AnnotationLayer.vue`（`position: fixed`，挂在弹窗外壳里）——选区旁（**上方**，放不下才翻到下方）浮出「添加附注」小按钮（`.an-fab`）；点它展开输入浮层（`.an-editor`：被选原文在上、输入框在下、被选段用虚线框标出，添加键跟随「发送快捷键」设置，Esc 只关浮层）；点高亮（选区已折叠时才响应，免得劫持拖选）进入编辑。`AnnotationChip.vue` 是页脚「发送」旁、快捷回复之后的「附注 N」按钮（有附注才出现，窄窗口只留图标与数字）与它的清单弹层：点一条定位到原文并闪一下，悬停出现编辑 / 删除。样式在 `popup.css` 的 `.an-*`，颜色 `--accent-annotation`（紫色，避开查找的黄与系统选中的蓝）。选区碰到已有附注时按钮变成「编辑该附注」（不重叠，D14）。
- **键盘**（`handleAnnotationKeydown`，规则同 `useTodoActions` 与 `useQuickReply`）：输入浮层只对焦点在它里面的按键模态（Esc、Enter、发送快捷键、输入法组词都归它；Enter 不会误提交答案，Esc 不会关窗），焦点在别处时按键照常给回答框；清单打开时对整个窗口模态（↑↓ 移动、Enter 定位、E 编辑、Delete / Backspace 删除、Esc 关闭，⌘W 放行）。浮层开着、里面有字时点发送，没添加的草稿并入附注而不丢。
- **重绘**：Markdown 重新渲染（深浅色、Mermaid 异步完成）会换掉 DOM，所以 `markdown-content-updated` 之后先 `annotations.reapply()` 再 `refreshFind()`；附注增删改、切换「查看源码」之后同样重绘（源码视图下选的是源码文字，高亮按原文匹配，匹配不到就不显示）。查找的 `<mark data-popup-find>` 与附注的 `<mark data-annotation>` 互不清除。
- **历史**：`HistoryDetail.vue` 显示已发送的附注、「复制为文本」带上（与 Agent 收到的区块同形：`> 原文` 一行加附注，条间空行）；`AskHuman --show-last` 也带。
- **没在真机上点过的**：Windows 与 Linux（本机只有 macOS，靠 vitest 覆盖修饰键与布局断言）、鼠标拖选多词（computer-use 的拖动在 WKWebView 里不产生选区，实点只用了双击与三击）、真输入法组词，见 `docs/PROGRESS.md`。

## 留言（Agent 不等回答的消息）

规格 `docs/specs/agent-notes.md`，计划与实施记录 `docs/plans/agent-notes.md`，设计期的浏览器原型 `src/prototype/popup-note*.html`（已被产品实现取代，见 `docs/development.md`）。留言是 `AskRequest.async = true` 的请求：Agent 没有在等它。弹窗里它是一张带「留言 · 无需回复」标签的卡，页脚左边是「稍后回答」（与提问共用 `PopupLaterButton`）、右边是一个主按钮。

- **状态**：`usePopupCore.ts` 的 `isNote`（`request.async`）、`noteReplyMode`（`request.replyMode`，缺省按 `off`）、`noteAction`（`received` / `interject` / `wake`）：回复模式是 `off`，或回复框、图片、文件与附注（含还没添加的草稿）都是空的 → `received`；有内容 → `interject`，模式是 `wake` 时 → `wake`。线上的留言仍是「题干为空 + 唯一选项『已收到』」的单选项形态（不认识留言的旧弹窗与 IM 就按它显示），所以 `selectOnly` 对留言不生效，`SequentialPane.vue` 也不画那个题和选项。
- **提交**：`received` 提交 `noteAcknowledgement(request)`（选中唯一选项、没有文字，Daemon 靠「没有内容」认出它）；`interject` 是普通回答；`wake` 先在页脚开确认气泡（`showWakeConfirm`），确认后 `submitPopup(submission, requestId, true)`——`wake` 只有这一处会置位。Daemon 的拒绝走 `PopupSubmissionAck.error` 的约定码：`needsWake`（模式已变成需要唤醒，补确认气泡）、`unavailable`（现在没法回复，卡片留着，回复框置灰，按钮回到「已收到」），其余是人读的文字。
- **回复模式的新鲜度**：`popup_agent_resolved` 与 `agent-resolved` 事件带可选的 `replyMode`；监听先于初值的拉取，用户激活这张卡时 Daemon 重算后重发；共享窗口回到前台时（`PopupInboxView.vue::appActivity`）对选中的留言再激活一次，停在卡上也能刷新。窗口期里最坏的结果是多一次唤醒确认，不会在没确认时唤醒。
- **列表与小窗**：`inboxKind` 对 `async` 请求返回 `note`；`InboxSidebar.vue` 的标题是「待答 N · 留言 M」（只剩留言时叫「留言 M」），留言行带「留言」标签（离开汇报是「离开汇报」标签），行上的「稍后答」旗标与提问一样。`inboxCollapse.ts` 里没有留言这个概念：留言和提问一样是待答请求（规格 N17、collapse C48），点「稍后回答」才收起，有一条没点稍后的留言窗口就不缩、切走也不缩；最后一个提问结束后若还有留言，直接显示下一条。
- **关窗就算已读**（规格 N15）：`PopupInboxView.vue::openClose`——窗口里只有留言、没有写了一半的回复时直接关；否则照旧弹「如何处理等待回答的请求？」，后果行多一项「N 条留言将标为已读」。「取消全部」与「取消当前请求」对留言提交「已收到」（`dismissSnapshot`），其余请求仍是取消。独立弹窗里关窗（⌘/Ctrl+W、标题栏）走 `usePopupCore.ts::doCancel`，对留言同样提交「已收到」；小窗里表单不收键盘，⌘/Ctrl+W 由收件箱接管（`PopupInboxView.vue::keydown`）。
- **颜色**：`tokens.css` 的 `--note` / `--note-ink`（青色，浅色与深色各一组），留言标签、卡片底色、「已收到」按钮与列表里的小标签共用。
- **离开汇报**（Cursor 离开模式下自动结束时存下的那条留言，`docs/specs/away-completion-guidance.md` §9.4）：Daemon 建弹窗请求时按 `native_request_id` 的 `cursor-away-report/` 前缀给它记 `AskRequest.away_report`（`awayReport`；只有留言、只有 Daemon 会记；「Agent 留言」开关关着时那张旧的「待阅汇报」卡不是留言，不带这个标记）。`usePopupCore.ts::isAwayReport` 让它的卡头标签叫「离开汇报」加月亮图标（单条留言页是「离开汇报 · 无需回复」），卡片与标签换成琥珀色：`tokens.css` 的 `--away` / `--away-ink`，`popup.css` 里 `[data-away-report]` 把 `--note` / `--note-ink` 指向它们，所以标签、卡片底色与边线一起变，其余留言的青色不动；琥珀不与蓝（提问、强调）、紫（附注）、绿（Agent 工作中）、红（错误）混。侧栏的折叠行并排两枚标签「离开汇报」「留言 ×N」（`PageRow.reportCount`，`InboxSidebar.vue`；N 数的是其余普通留言，`noteCount` 仍含汇报；混合行是「+N 离开汇报」「+N 留言」），读屏读出两枚标签的文字。记入历史时协调器把请求的标记写进 `HistoryEntry.away_report`（见下面的「历史」）；加标记之前已写入的条目认不出，仍是普通留言；IM 渠道仍按普通留言显示。`scripts/development/popup-request-page-verify-appearance.mjs away-report` 在浅色与深色下断言汇报的卡、标签、侧栏标签与普通留言不同色，且汇报的 `--note` 就是 `--away`。
- **历史**（规格 N3）：`HistoryDetail.vue` 对 `async` 条目不画那个空题与「已收到」选项，meta 行带「留言」标签，状态条写「由 … 处理」；只确认过的显示「已收到」小标，回复过的显示「回复」块——送达方式（插话 / 唤醒，取自 `HistoryEntry.noteReply.delivery`，是回复那一刻的走法）、文字、附件与附注，「复制为文本」同样只带这些。回复的附件排在 Agent 的附件之后编号，与后端 `AttachmentIndex` 的顺序一致（`useHistoryPreview.attachments`），附件筛选与搜索也算上它们；列表行带「留言」小标签，搜索认「留言」「插话」「唤醒」和回复的文字。标过记的离开汇报（`HistoryEntry.away_report`）在列表标签与详情的 meta 标签上换成同一个月亮与琥珀色的「离开汇报」（沿用 `[data-away-report]`），仍能用「留言」搜到，搜「离开汇报」也能找到；英文标签较长，汇报行的标题行允许换行，保住 Agent 标签；回复走法、状态、复制与范围、附件筛选照旧。附件小方块抽成 `HistoryAttachments.vue`，Agent 的附件与回复的附件共用。

### 会话页（同一会话的留言与提问：一页，提问为界）

规格 `docs/specs/request-page.md`（决策编号 R / S / C 均指其 §3；它之前的留言成组规格 `docs/specs/agent-note-groups.md` 的 G / H 编号仍然有效），计划与实施记录 `docs/plans/request-page.md`（§11 记着每一期的偏差、证据与已知局限），开发时用的原型与基线工具见 `docs/development.md`。**只在界面层成页**：Daemon、IPC、IM、历史、通知都不知道有「页」，`PROTOCOL_VERSION` 与 iOS `PROTO` 都不变；每条留言、每个提问仍是各自的请求，回复、附注、草稿与提交都挂在各自那一条上（G1、C1）。页的控制器 `useRequestPage` 管理留言和提问，由各成员通过 `PageMemberPort` 接入。

- **谁成页**（`requestPageProjection.ts::groupPages`，S1–S3、S10）：`inboxKind` 是 `note`，或是合格的 `ask`（AskHuman 提问与 What's next；权限确认、Stop 确认不入页），且 `project` / `agentKind` / `agentSessionId` 三者都非空，才有会话键。**提问是合并的分界**（R8、S24）：同键下恰好 1 个提问时，页 = 排在它之前的留言 + 它；排在它之后（`sequence, requestId`）的留言不进这一页，自成一行（≥ 2 条是「留言 ×N」，一条是单条留言行），所以同一会话有待答提问时可以有两行。没有提问时 ≥ 2 条留言成一页；卡数 < 2 仍是今天的单条页。同键有 ≥ 2 个提问时不合并任何提问：留言只在自己之间成页（一组一行），每个提问各占一行；**正开着的页不因第二个提问到达而拆**（`HeldPage`：锁住打开时在页上的留言与原提问，其余没被锁住的留言合成一行，别的提问各占一行；原提问走了、窗口收起或与它竞争的提问走了才释放）。没有单独的开关（S16）：没有留言就没有合并，提问页与今天一样。一行的四个值不必相同（`PageRow`）：卡按 `sequence, requestId` 排、提问永远最后；行占最早一张卡的位置（`sortSequence`）；行的标题与预览取提问（`face`）；给主机的代表请求取提问，没有提问取最早留言（`representativeId`）。请求号按码点序比较（`inboxQueue.ts::compareInboxPosition`，与 Daemon 的字节序一致，不用 `localeCompare`）。行键按种类取代表请求（`['ask', 提问号]`、`['notes', 最早留言号]`、其余 `['request', 号]`），单卡与多卡形态用同一个键，同一会话的两行互不冲突。侧栏、小窗、稍后、「下一条」都读这同一份投影（`PopupInboxView.vue::projectRows`、`pageController.rowOf`；`inboxQueue.ts` 有统一的比较器，`inboxCollapse.ts` 一行一条）。
- **列表**：`InboxSidebar.vue` 里混合行的小标签是「+N 留言」（英文「+N note(s)」，读屏读作「共 N 条留言和 1 个提问：」），纯留言行仍是「留言 ×N」，下面叠两层薄片；页里有离开汇报时，行首并排两枚标签「离开汇报」「留言 ×N」（见上「离开汇报」）。悬停图标只有「稍后回答」（整页）；混合行没有「全部已收到」（`canAcknowledgeAll` 要求没有提问），右键菜单同。未读、草稿、全部稍后（`allLater`）按成员聚合，项目与标题的计数仍数请求（S15）。小窗里的列表就是这份列表，一页一行；同一会话有待答提问时可以有两行（提问页，和排在提问之后的留言行）。
- **页框归收件箱，请求是成员**（机制 M2，计划 §1.2）：一次「访问」（一行）对应一个物理页框 `PopupFrame.vue`，标题栏、卡栈 `.content`、页脚、停靠位、预览列、附注层与浮层都在里面，由收件箱按访问挂载。访问键由 `inboxVisits.ts::reconcileVisitKeys` 对账（一行一键；成员增减、整页拆成单条都不换键；一页拆成两行时，正在看或正在编辑的成员保留这个访问），所以框架、幸存卡的节点与正在编辑的输入框始终是同一个 DOM 节点。每个请求是页的一个**无界面成员**：`PopupMember.vue` 调一次 `createPopupContexts(scope)`，把核心登记进收件箱的 `members`（`shallowReactive` 的 `Map`，与懒挂载的 `mounted` 核心池分开），随请求卸载而撤销；`PopupRegions.vue` 按成员渲染各区域，每个成员的一份放在以请求 ID 为键的 `MemberProvider.vue` 里，区域里的组件照旧 `usePopupContext()`；`PopupFooter.vue` 的页脚和主按钮由访问持有，页脚里的请求专属控件才随成员切换。**不用 Teleport 把一个请求的件送进另一个请求的 DOM**（Teleport 向目标末尾追加，改投会搬动幸存节点，焦点与输入法组词都保不住）：弹窗里留下的 Teleport 只有 `AnswerComposer` 的停靠位（每个表单自己的目标）与挂在 `body` 上的菜单和浮层。独立弹窗（`PopupView.vue`）是同一个框架加一个成员的门面；单卡页就是框架加一张卡，DOM、几何与行为与重构前逐格一致（基线工具钉住）。展示访问、代表与向主机的页声明只从 `useInboxPresentation.ts` 一个点写。
- **卡**（`.content.ng-flat`，`flex-flow: row-reverse wrap` 的平铺兄弟，没有外壳与卡槽）：留言卡 = 卡头 `PageCardHead.vue` + `NoteBody.vue`（单条留言与页上的一张卡是同一个组件，输入框只此一个实例，成页与拆页不重建）；提问卡 = 提问卡头（蓝色标签「提问」加时间，没有「只收这条」的对勾）+ 今天提问页的全部内容（题干、`QuestionCards` / `SequentialPane`、待办）。单卡页没有卡头，标题栏的相对时间在多卡页上去掉。卡到达时淡入、不抢焦点（`useNoteVisitLayout.ts`：新卡插在可见的卡之前时，用「旧 DOM 取可见锚、更新后读一次残差、至多写一次 `scrollTop`」保持阅读位置；提问进场只淡入不平移；`prefers-reduced-motion` 下不播，正在播的也取消）；页首次打开从最上面开始，焦点在提问的答题区（答题区进入视野才聚焦，S9）。
- **页控制器**（`useRequestPage.ts`）：属于收件箱，不属于任何一个请求。核心通过 `pageMemberLink.ts` 的 `PageMemberLink` 接入页，并向页登记自己的 `PageMemberPort`（分 `note` 与 `ask` 两种）。窗口级的键盘、粘贴、拖入与语音只有一份监听，经 `routeKey` / `routePaste` / `routeNotePaste` / `routeAttachmentKey` / `routeNativeKey` / `routeSpeech` 交给对的那张卡，原生 PDF / Quick Look 预览键交给页上全部成员，由 `acceptsWindowInput()` 恰好放过一个核心处理一次。附注、查找与预览按页合并：每张卡的附注各自从 ① 起编号，提问的页脚芯片显示整页合计，清单按卡分组（`PageAnnotationChip.vue`）；⌘F 一个访问一个查找会话，覆盖页上全部卡（`useFindSession.ts`、`noteVisitFind.ts`）；每个访问一个预览所有者（`previewOwnerOf`）。
- **粘贴、拖入与语音的去向**：拖入的瞄准、可接收判断、投递与提示共用一条解析路径（`useInboxDrop.ts`、`pageController.noteCardAt` / `dropMember`）。混合页和纯留言页都按松手时的落点分卡：留言卡给该留言第 0 题并给整张卡画虚线框与胶囊（`NoteDropFrame.vue`：留言卡是页里一段相邻元素，框按它们量出来，画在窗口层的 `drop-hint` 槽里、裁在滚动区的可视区内随卡滚动；不放进 `.content`，给它加定位会改掉每张卡的 `offsetParent` 与绘制顺序），提问题卡给指针下那一题。混合页的页头、空白及没有独立题卡处给提问的当前题，侧栏混合行给该行的提问。纯留言的侧栏行与页内无卡处，若该页已打开且其中有留言卡持有焦点（含附件芯片），给那条留言，否则给该行最新一条。严格选择题与不收附件的留言只报自己的拒收提示。粘贴图片仍跟当前编辑框，回形针归属不变。语音在混合页上整页同一时刻至多一个录音（提问也算）：有录音时快捷键、任一麦克风、Esc 都只停止它，不在同一次动作里开始另一个（原生事件不带会话号，停与开必须是两次明确的动作）；没有录音时快捷键从回复框已打开且有焦点的留言开始，否则从提问当前的答题处开始，麦克风从自己的那张卡开始；严格选择题没有答题框，不能听写（`canDictate`）。纯留言页仍是一次动作里停上一条、开下一条。
- **回复位与发送键**（留言卡，`NoteBody.vue`，规则同 H5、H6）：三态——安静（一行「↩ 回复这条」）、输入中（真实的 `AnswerComposer`，有字时出现「完成 ⌘↵」）、待发送（虚线气泡 + 铅笔 + ×，输入框藏起但仍挂着）；同一时刻只有一张卡的输入框是开的（控制器的 `openId`）；**按下（`mousedown`）就生效**，键盘走 `click` 且 `detail === 0`：打开别的卡会让上一张折起、下面整体上移，等松开再点就落在别的东西上。带提问的页首开时所有回复位都是安静的一行（S9），纯留言页仍是最新一条默认展开。发送键两段式：焦点在已打开的留言回复框里且这条有内容时 ⌘↵ 是「完成这条」，否则发整页；键帽跟着走（这条留言的「完成」独占键帽，页脚发送没有键帽；其余时候在提问的发送上）。
- **发送整页与取消整页**（S6–S8；`useMixedPageSend.ts`、`mixedPageCancel.ts`，以及 `PopupInboxView.vue` 的 `paging` / `settlePaging` / `finishMixedPage` / `finishPage`）：点发送（按钮、⌘↵、快捷回复预设、armed 指令都收口到页）的那一刻冻结批次，即页上有哪些请求、什么意图，此后新到的留言不进这一批（排在提问之后的在自己的行里，不被发送、取消、标看过，草稿也不动；排在提问之前、同步迟到的出现在页上，但不在批里）；页上每张卡都就绪才能发。留言从旧到新各走自己的路由（没内容 = 已收到，有内容 = 插话；**混合批永不授权唤醒**，唤醒与否由主机按回复模式裁决），**最后交提问**；停在第一个失败的那条，原因写在它的卡下，再发从那里接着；别处已处理的留言不算失败。**「已发送」的回执只认原提问自己的 `popup-inbox-terminal`（`winner === "popup"` 且 completion 为 `sent`）**，不认 `submitPopup` 的返回，也不借留言的结果：取消、被别处（比如手机）抢答都没有本端的发送动画。S8：页上有 ≥ 1 张留言卡时，提问没答发送是灰的（「答了」由提问核心判断，只有附注不算；单独的提问页不变）。**取消整页**：冻结范围，一张卡都没写时直接做，否则弹页内确认（`DiscardSummary` 七类丢弃项），留言从旧到新标「已收到」、最后取消提问；失败面的「保留 / 重试失败项」只重试冻结范围里失败的那些。关窗仍是各请求自己的规则（`openClose`、`dismissSnapshot`，S14）。
- **离开、到达与冷启动**（S11、S12，`PopupInboxView.vue::leavePage`）：一条留言离开（别处处理、点「只收这条」、Agent 撤回）只拿掉那一张卡；提问走了：本端发送或取消完成时整页（提问和它之前的留言）一起离开，之后到的留言行留下；提问被别处答走而它之前的留言还在时，这些留言与后来的留言行合并，保持已打开的那一页（编辑器与阅读位置不动）；留言走光只剩提问，回到单条提问页；全程同一个框架、同一个输入框，不做切换动画，已写的字、展开状态、滚动位置不动。提问到达留言页时，页末追加提问卡、页脚内容换成提问的、列表行变成「+N 留言」，排在它之后才到的留言自成一行；下一个提问吸收排在它之前的留言时，已打开的留言页原地变成提问页。持有预览面板的卡离开时把面板列还回去，面板还在而换了代表则按新代表重排一次（`previewWanted`、`leavePage` 的 `heldPanel`）。冷启动（`popup_inbox_init` 的快照）时已有的整页（含已拆成提问页与留言行的会话）一次批量打开，没有逐请求的到达气泡。小窗展开时回到最后浏览的那次访问，即使它的行已因提问离开而换了代表；它的代表结束时，记住的成员交给同一访问里还在的成员（`useInboxPresentation.ts::registry`、`removed`）；展开的窗口里正显示的成员始终挂载、但不因此标看过（`PopupInboxView.vue::mounted`），所以取消整页部分失败后重试、页缩成单条时，最后一张未读的留言不会只剩空面板。提问初始化慢或失败时，页上其余卡照常可读可写，页脚是一枚同题型、灰的发送按钮（没有键帽），提问就绪后真按钮落在同一位置；一张就绪的卡都没有则整页是加载中或错误。
- **到达时的页脚**：留言页转为提问页时，页脚、主操作按钮和该按钮的标签文本节点都保持原节点。WebKit 在侧栏更新与页脚替换发生于同一轮时会把读到底部的位置夹到临时的滚动范围；Chromium 没有复现这个跳动，`popup-request-page-verify-reading.mjs` 断言这三个节点在等待和就绪时保持同一 DOM 身份，覆盖只看像素位移会漏掉的回归。桌面在按下和松开时比较按钮的动作，两次动作不一样就不执行，键盘仍可照常触发；`popup-request-page-verify-footer-press.mjs` 用真实鼠标事件检查提问到达和撤回两个方向，也检查动作没变时点按仍生效。
- **主机与页声明**：Rust 侧不动。打开或重组页时，`useInboxPresentation.ts` 的声明账本先给留言逐个 `popupInboxActivate`（各自重算回复模式），最后 `popupInboxActivate(代表, 页上全部成员)`；`popup_inbox.rs::activate_page` 认页上全部成员都是「当前」（H17，`page` 不限 kind，各自的附件预览才开得起来），只有代表是 async 留言时才向 Daemon 发 `PopupFocused`。同一份 `(访问键, 代表, 有序待答 ID)` 只声明一次，换代表不能写成 `select(新 ID)`。
- **键盘、读屏与窄窗**：页上有留言卡且提问就绪时，内容区的第一个元素是 `QuestionSkipLink.vue`（「跳到提问」/ "Go to question"）：静息时用 `clip-path` 藏起、不占版面，Tab 到它才显示，Enter 或空格把焦点交给答题处（自由回答的文本框、严格选择题的 `role="region"` 题卡、分步当前一步），已写的草稿与选区不动。窄窗时页脚放不下就折行、靠右对齐（`popup.css` 的 `.popup-main .footer:not(.note-footer)`；留言页脚 `note-footer` 仍是一行，`≤ 400 px` 的紧凑布局与带附注芯片的页脚原有的折行规则不变）：真实弹窗主栏最窄 420 px（`popup_size::MIN_WIDTH`），英文多问题页脚在这个宽度下是两行。

## 多 Mac 统一作答与远端只读附件（Mac Multiplex）

规格见 [`docs/specs/mac-multiplex.md`](specs/mac-multiplex.md) §7.1。多 Mac 互联开启后，其它已配对且未暂停接收的 Mac 发来的提问、权限确认、Stop 确认、Agent 留言与离开汇报，直接进入同一个合并作答窗口：

- **身份与分组**：Daemon 为远端镜像分配不透明 UI 键（`remote/<uuid>`）并映射 `(hostId, originRequestId)`；侧栏按 `(hostId, originProjectKey)` 分组并标出 Mac 名称徽标，存在远端条目时顶部提供纯视觉 Mac 筛选条（收起小窗时自动绕过，不因隐藏条目误关窗）。会话页键隔离在 `(hostId, originProjectKey, agentKind, nativeSessionId)`（`agentKey` 按首个冒号拆分，兼容含冒号会话 ID），页内按 Origin 的 `(originSequence, originRequestId)` 排序。
- **权限 / Stop 与待办**：权限确认与 Stop 确认在共享页框顶部醒目提示「此操作将在『目标 Mac』上执行」，提交选项携带 Origin 下发的原始 `wireIndex`。远端请求待办由 Origin 权威托管（`popup_remote_todos_get` / `popup_remote_todo_op`，新增按草稿复用 `clientMsgId` 幂等）；提交答案只传 `todoIds` 与用户输入，由 Origin 统一并入与出队，防止双拼。
- **终态、取消与草稿**：前端按 `thisDesktopWon` 判定本端胜出动画（不再硬编码 `winner === "popup"`）；跨 Mac「全部取消」在共享串行队列外并发派发、逐机汇报失败且不阻塞本机操作；唤醒快照（`fromSnapshot`）合并提醒且不误展开已收起的小窗；仅在 Origin 明确回报 `cancelReason == "caller_disconnected"` 时保留远端草稿。
- **远端只读附件与路径安全**：远端条目禁用所有本机文件系统操作（打开原文件、访达定位、本地拖出、聚焦终端、Git Diff）；点选附件预览时由 `app/popup_remote.rs` 先完成远端分块拉取（不占用 2 槽本地读盘信号量），落入 `0700`/`0600` 私有只读临时目录后交由现有预览面板与 Quick Look，并在切页、终态、空闲、退出与 `Drop` 时自动清理。远端 Markdown（弹窗、Watch 与 Transcript）经 `MarkdownContent.vue` 的 `remote` 隔离，严格禁止本地图片读取与本机文件路径链接打开。
