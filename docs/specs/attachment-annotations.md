# 设计规格：附件与回复图片的附注能力（Attachment & Image Annotations）

> 状态：**已定稿（2026-12-07，完成全部设计决策对齐；暂未编写实现代码）**
> 交付约定：下方 P1–P4 为内部工程分期，**正式启动实施时一次性端到端全部交付（Desktop + iOS + Rust 烘焙 + 历史回显）**。
> 覆盖端：Desktop（Mac / Windows 弹窗右侧预览栏 + 历史窗口只读回显）+ iOS（WebMarkdown / 原生回落 / 图片浏览器 / 回复图预览）+ Daemon 本地烘焙 + CLI / MCP 输出。
> 关联既有：正文附注（`src/lib/annotations.ts`、`src-tauri/src/annotations.rs`、`ios/AskHuman/Resources/WebMarkdown/annotations.js`）、附件预览（`AttachmentPreviewPanel.vue`、`AssetViews.swift`、`ImageViewers.swift`）、iOS 预览下采样（`src-tauri/crates/ah-preview`）、MCP 图片内联（`src-tauri/src/mcp/ask.rs`）。

---

## 1. 背景与目标

AskHuman 已支持对 Agent **消息正文**划词添加附注（输出 `[user_annotations]`）。实际工作流中，大量待评审内容位于附件与回复图片中：

1. **AI 发来的附件与本地链接**：长篇 Markdown 设计稿 / 计划文档、代码与纯文本文件、Diff 补丁、UI 截图 / 架构图 / 原型图（含消息内联本地图片）。
2. **用户自己拖入/粘贴到回复里的截图**：用户截屏粘贴或手机选图后，直接点击展开并在图上圈出问题、打上编号附注，无需切换第三方截图工具。

**核心目标**：
- 在 Desktop 和 iOS 现有预览体验上，用一套统一模型与协议同时覆盖 **文档类附注（Markdown / 文本 / 代码 / Diff）** 与 **图片类附注（AI 图片附件 + 内联本地图 + 用户回复截图）**。
- 图片标注采用 **「客户端传轻量矢量元数据 + Mac/PC 本地统一烘焙」** 架构，零额外手机上行流量、跨端视觉 100% 一致、原图永不被改写。
- 融合高星开源项目实战经验（`backnotprop/plannotator` 16.8k★、`benjitaylor/agentation` 5.6k★、`yoshiko-pg/difit` 3.4k★、`microsoft/SoM` 1.6k★、`petergyang/human-review` 1.5k★、`rixinhahaha/snip` 355★）：视觉上让多模态模型「一眼看图找 ①②③」，文本上同步提供精确像素区域坐标，且不重复消耗图片 Token。

---

## 2. 已确认设计决策表

| 编号 | 决策项 | 结论 | 状态 |
| --- | --- | --- | --- |
| A1 | 核心覆盖范围 | **图片 + Markdown 一并纳入完整规格**，同一预览面板全覆盖：AI 显式附件（Markdown / 文本 / 代码 / Diff / 图片）、消息内联本地图片、消息链接打开的本地文件，以及**用户拖入/粘贴到回复里的图片** | 已定 |
| A2 | 图片标注原语 | **框选（Box）+ 点标（Pin）+ 箭头（Arrow）**，每张图内自动递增编号 **①②③…**；不做自由画笔（Freehand） | 已定 |
| A3 | 图片无文字标记 | **允许纯标图、不填单条文字**（例如框完 ①② 后统一在回复框里写「把 ① 移到 ② 左边」）；仍正常烘焙编号并在文本输出该编号与区域 | 已定 |
| A4 | 图片表达范式 | **原图永不改写**；本地烘焙高对比度编号标记（①②③ + 图形）到临时标注图副本；文本每条附带精确像素区域；MCP 自动内联标注图 | 已定 |
| A5 | iOS & 远端渲染架构 | **客户端（iOS / 远端 Console）只传轻量矢量元数据（EXIF 转正后 `0.0–1.0` 归一化坐标）**，由宿主 Mac/PC daemon 统一在原图上本地烘焙；用户在 iOS 回复里新选的图片走现有原图上传 + 附带矢量元数据 | 已定 |
| A6 | 回复图片回传策略 | 用户回复截图加批注后，**仅把烘焙后的标注图放进 `[files]` / MCP 内联图片**（不占双倍图片 Token）；干净原图保留在临时目录/历史供编辑重绘，并在 `[user_annotations]` 标题括号中以备用路径附带供 Agent 按需读取 | 已定 |
| A7 | 输出区块组织 | **复用现有 `[user_annotations]` 区块**，正文附注格式零变更；附件与回复图条目用 `# <主路径>` 文件头分组归属 | 已定 |
| A8 | 汇总与管理 UX | **统一汇入现有底部「附注」面板**（按来源分组：正文 / 各附件 / 回复图片），点击条目自动打开/切到对应预览并高亮/闪动定位；附件胶囊与回复图缩略图显示紫色数量角标 | 已定 |
| A9 | 图片预览交互模式 | **默认保持「查看/平移」手势不被破坏**；预览顶栏增加工具切换（`浏览｜框选｜箭头｜点标` + `撤销`），落笔原地弹轻量输入气泡（可留空回车确认），桌面支持快捷键与 `⌘Z` 撤销 | 已定 |
| A10 | 文本坐标制式 | 内部与线协议用 EXIF 转正后 `0.0–1.0` 归一化坐标；发给 Agent 的文本用**最终落盘标注图的真实像素坐标 + 标题 `(W×H)`**（对齐 Plannotator 16.8k★ / Agentation 5.6k★） | 已定 |
| A11 | 主图与备用原图层次 | **两类图片统一以主看图（annotated）作 `#` 标题**，干净原图降级到标题括号作为来源/备用说明，避免像两张并列图 | 已定 |
| A12 | 超大图烘焙尺寸上限 | 原图长边超过 **`2560px`** 时，烘焙标注图按比例缩至长边 `2560px`（`Lanczos3`）输出 PNG，文本像素坐标同步按烘焙图尺寸计算；干净原图保持原始分辨率备用 | 已定 |
| A13 | 图片标记配色与删除重排 | 删除标记后**自动连续重排**（始终 ①②③ 无空号）；采用**统一醒目主色（`#FF3B30` 红底白字/红框）+ 白色外描边（halo）**，抗深浅底色、画面干净克制 | 已定 |
| A14 | Markdown / Diff 视图切换 | 每条文档附注记录创建时的视图模式（`rendered` / `raw`）：在各自视图原地高亮，切到另一视图保留在底部抽屉，点击抽屉条目自动切回对应视图并滚到高亮；源码态附精确行号，渲染态附最近标题 + 原文引用 | 已定 |
| A15 | 配额上限与仅附注提交 | **单个附件 / 单张图片最多 50 条，单次请求总计最多 300 条**（每条 note 上限仍 `2000` 字符）；仅含附件/图片附注、无其他文字回答时同样允许直接提交 | 已定 |
| A16 | 工程分期与交付方式 | 规格拆分为 P1–P4 四个工程阶段；**正式实现时一次性完成 P1–P4 端到端交付** | 已定 |

---

## 3. 坐标系与缩放/压缩安全性

AskHuman 在 Mac → iOS 附件传输时会对大图做下采样（`src-tauri/crates/ah-preview/src/lib.rs` 生成 EXIF 转正后的缩略 AVIF 预览）。为保证跨端零偏移，采用三层坐标分离：

1. **交互层、草稿、历史与 `AHProtocol` 线协议**：一律使用 **EXIF 转正后的归一化浮点数 `0.0..=1.0`**（Box: `x, y, w, h`；Arrow: `x1, y1, x2, y2`；Pin: `x, y`）。无论设备 DPR、缩放倍数、还是 iOS 预览图是否下采样，几何位置严格一致。
2. **Mac/PC Rust 本地烘焙引擎**：解码原图 → 先应用 EXIF orientation 转正 → 若长边 `> 2560px` 则等比缩至长边 `2560px`（`FilterType::Lanczos3`）得到最终烘焙尺寸 `W × H` → 将 `0.0..=1.0` 映射到 `W × H` 绘制高对比标注 → 写出 PNG 标注图副本（原图磁盘文件保持原分辨率、永不改写）。
3. **Agent 文本输出**：基于最终落盘标注图的真实像素 `W × H` 换算整数像素坐标，并在标题行标明 `(W×H)`。即使云端视觉模型内部二次缩图，图上物理烘焙的 ①②③ 与像素比例同步缩放，且 Agent 如需本地脚本裁剪仍有精确基准尺寸。

---

## 4. 统一数据模型

### 4.1 附注目标（`AnnotationTarget`）
```ts
type AnnotationTarget =
  | { kind: "message" }                                       // 消息正文（兼容既有无 target 条目）
  | { kind: "attachment"; index: number; path: string; assetId?: string }  // AI 显式 -f 附件
  | { kind: "linkedFile"; path: string }                      // 消息内联本地图片或链接打开的本地文件
  | { kind: "replyImage"; questionIndex: number; imageId: string; filename: string }; // 用户回复图片
```

### 4.2 文档类附注（Markdown / 纯文本 / 代码 / Diff）
```ts
interface TextAttachmentAnnotation {
  id: string;
  target: Exclude<AnnotationTarget, { kind: "replyImage" }>;
  viewMode: "rendered" | "raw"; // 创建时所处视图，点击抽屉条目自动切回该视图
  quote: string;                // 选中文本（清洗沿用 fold_whitespace + middle_truncate）
  note: string;                 // 必填，trim 后非空，上限 2000 字符
  lineStart?: number;           // 1-based 源码行号（raw / text / diff 精确记录）
  lineEnd?: number;
  heading?: string;             // Markdown rendered 态所属最近标题（如 "## 3.2 超时策略"）
  diffSide?: "old" | "new";     // Diff 视图旧/新侧标记
  anchor?: { start: number; end: number }; // 本地高亮恢复用偏移，不发给 Agent
}
```

### 4.3 图片类附注（`ImageAnnotationSet`）
```ts
type ImageMarkGeometry =
  | { kind: "box"; x: number; y: number; w: number; h: number }       // 0.0..=1.0, w > 0, h > 0
  | { kind: "arrow"; x1: number; y1: number; x2: number; y2: number } // 尾(1) → 箭头(2)
  | { kind: "pin"; x: number; y: number };

interface ImageMark {
  id: string;
  number: number; // 1-based，每张图独立从 1 递增；删除后自动连续重排
  geometry: ImageMarkGeometry;
  note?: string;  // 允许留空（纯标图）；非空时上限 2000 字符
}

interface ImageAnnotationSet {
  target: AnnotationTarget; // attachment | linkedFile | replyImage
  marks: ImageMark[];       // 单图上限 50 条
}
```

---

## 5. 给 Agent 的输出协议

### 5.1 文本输出（CLI stdout & MCP 文本块）
复用现有 `[user_annotations]` 区块；正文附注格式零变化；附件与回复图条目按文件分组，**`# <path>` 始终是 Agent 首要阅读的主文件**，备用原图降级到标题括号中：

```text
[files]
/tmp/askhuman/<req_id>/annotated/reply-1-annotated.png

[user_annotations]
> 正文里选中的某句话
正文附注保持现有格式完全不变

# /abs/path/docs/design.md (L42-L45)
> 默认超时 60s
改成 30s，并且允许在配置里覆盖

# /abs/path/docs/guide.md (## 3.2 超时策略)
> 客户端在重连前等待 60 秒
同步改成 30 秒

# /tmp/askhuman/<req_id>/annotated/mockup-1-annotated.png (1512×982; annotated copy of /abs/path/mockup.png)
[1] box (x=182, y=38, w=420, h=160)
这个按钮内边距太窄，左右改成 12px

[2] arrow (from 920,180 to 1180,95)
右上角图标换回线框风格

[3] pin (x=760, y=820)

# /tmp/askhuman/<req_id>/annotated/reply-1-annotated.png (1512×982; unmarked original: /tmp/askhuman/<req_id>/q1/reply-1.png)
[1] box (x=310, y=420, w=540, h=220)
把这里和刚才发给你的设计稿对齐
```

**多题场景（`# Q1` / `# Q2`）**：
- 若用户给 Q2 拖入回复截图并批注，`# Q2` 下的 `[files]` 放 `/tmp/askhuman/<req_id>/annotated/q2-reply-1-annotated.png`；
- 末尾 `[user_annotations]` 中用完全相同的 `# /tmp/askhuman/<req_id>/annotated/q2-reply-1-annotated.png (W×H; unmarked original: ...)` 标题，Agent 可零歧义关联回 Q2 的图片。

**仅含附件/图片附注的提交**：
- 沿用现有正文附注语义：若所有题目回答均为空但存在任意附件/图片附注，直接输出 `[user_annotations]`（以及有回复图时的 `[files]`），既不是「未作答」也不是「取消」。

### 5.2 MCP 通道（`src-tauri/src/mcp/ask.rs`）
- **回复图（已批注）**：`[files]` 只放 `annotated` 路径 → `text_result_with_images` 自动将其作为 `ContentBlock::image` 内联给模型（仅 1 张图，不重复内联干净原图）。
- **AI 图片附件（已批注）**：MCP 额外从 `[user_annotations]` 解析本次请求生成的 `annotated` 路径并内联为 `ContentBlock::image`（与 `[files]` 去重，确保同一张标注图不重复内联）。
- **安全边界**：MCP 仅内联路径落在本次请求 `temp/askhuman/<req_id>/annotated/` 或 `[files]` 中合法可读的图片文件，避免被用户自由输入中的任意路径诱导读取磁盘其他文件。

### 5.3 JSON 输出（`--json`）与 `--show-last`
- `--json`：保持现有 `user_annotations` 字段（正文附注）结构不变，新增 `attachment_annotations` 数组，每项包含 `targetKind`、`path`、`annotatedPath`、`originalPath`、`viewMode`、`lineStart`/`lineEnd`/`heading`、`naturalWidth`/`naturalHeight`、`bakedWidth`/`bakedHeight` 及含归一化与像素双坐标的 `marks` / `entries`。
- `--show-last`：缩进渲染正文与附件附注（含主图/备用原图路径与各条目），上下文压缩后可完整恢复。

### 5.4 安全清洗与校验（单一入口 `Coordinator::try_submit`）
- 路径 / 文件名 / 标题剥离所有 C0/C1 控制字符、换行符和行分隔符（`\u{0000}-\u{001F}`、`\u{007F}-\u{009F}`、`\u{2028}`、`\u{2029}`），防止伪造 `#` 分组头或 `[files]` 区块。
- 坐标 fail-closed 校验：拒绝 `NaN`/`Infinity` 或超出 `0.0..=1.0` 的数值；`box` 要求 `w > 0 && h > 0` 且 `x + w <= 1.0`、`y + h <= 1.0`；`arrow` 要求起点与终点不完全重合。
- 授权校验：烘焙仅允许读取本次请求通过 `attachment_owner` 授权的文件或本次请求上传落盘的回复临时图。
- 配额裁剪：单文件/单图最多保留 **50 条**，单次请求跨正文+所有附件/图片总计最多 **300 条**，每条 note 截断至 `2000` 字符，quote 保留 `2000` 字符（文本渲染中段省略至 `300` 字符）。

---

## 6. Rust 本地烘焙引擎（`src-tauri/src/image_bake.rs`）

1. **解码与转正**：使用现有 `image` crate 读取原图并解析 EXIF orientation 转正为 `RgbaImage`。
2. **尺寸封顶**：若 `max(W, H) > 2560`，使用 `FilterType::Lanczos3` 等比缩放到长边 `2560px`，记录烘焙后尺寸 `W × H`。
3. **高对比绘制规范**：
   - 统一醒目主色 `#FF3B30`（红）+ **白色外描边（halo）**，在深色/浅色截图下均清晰可读；
   - 线宽与徽章半径按短边自适应：`stroke = clamp(min(W, H) * 0.004, 2, 8)`、`badge_r = clamp(min(W, H) * 0.018, 12, 32)`；
   - **Box**：带白色外描边的圆角矩形 + 左上角编号圆章（自动避让画布边缘，靠边时内缩至框内左上角）；
   - **Arrow**：带白色外描边的线段与实心三角箭头 + 尾端编号圆章；
   - **Pin**：实心带白边圆章（下方带小定位尖角指向精确点位 `(x, y)`）；
   - **数字字形**：内置极简抗锯齿位图/矢量字形（仅 `0–9`，支持 `1..=50` 两位数），零系统字体依赖，Mac / Windows / Linux 渲染逐像素一致。
4. **落盘与清理**：写入 `temp/askhuman/<req_id>/annotated/<sanitized_stem>-<n>-annotated.png`（无损 PNG），生命周期随现有 `request_temp_dir` 管理；原图绝不修改。
5. **失败降级**：若遇到损坏文件、超大内存保护拒绝或不支持格式，不阻断回答提交——回退为输出原图路径 + 文本附注并记录日志。

---

## 7. Desktop 与 iOS 交互设计

### 7.1 统一汇总与跳转
- **底部「附注」胶囊与抽屉**：计数合并正文 + 全部附件 + 回复图附注；抽屉内按来源分组展示（`消息正文` / `<附件名>` / `<回复图名>`）。
- **一键定位**：点击抽屉内任意条目时：
  - 正文附注：滚动消息并闪动高亮（现有行为）；
  - 文档附件：自动打开/切到右侧预览栏对应文件、切回该条目的 `viewMode`（`rendered` / `raw`）、滚动并闪动高亮；
  - 图片附件 / 回复图：自动打开/切到对应图片预览并闪动高亮对应编号标记 ①。
- **数量角标**：附件胶囊与回复图缩略图右上角显示轻量紫色角标（`--accent-annotation`），展示该文件当前附注条数。

### 7.2 文档类预览标注
- **Desktop**：在 `AttachmentMarkdownContent`（渲染态）、`<pre>`（源码态与纯文本/代码）及 `AttachmentDiffPreview`（Diff 态）复用 `src/lib/annotations.ts` 划词浮条与紫色高亮。渲染态向上查找最近 `h1–h6` 记录 `heading`；源码态/纯文本/Diff 直接记录精确 `lineStart–lineEnd`。
- **iOS**：在附件预览的 `WebMarkdown` 中复用 `annotations.js` / `notes.js` 长按选词菜单（`Add annotation` / `Edit annotation`）。

### 7.3 图片预览标注（Desktop `AttachmentImagePreview` & iOS `ImageViewers`）
- **工具栏**：`[ 浏览 | 框选 | 箭头 | 点标 ]` + `撤销`（Desktop 支持快捷键与 `⌘Z`）。
- **手势隔离**：默认 `浏览` 模式（保持滚轮/双指缩放与拖拽平移完全不变）；切换标注工具后直接拖框 / 拖箭头 / 点落点。
- **原地轻气泡**：落笔立即生成下一序号 ①②③ 并在旁弹出轻量气泡输入框——可直接输入附注，也可留空回车/点外侧保存为无文字标记；点击已有标记可编辑文字、拖拽调整位置或删除（删除后剩余标记自动连续重排 ①②③）。
- **缩放同步**：矢量标注层绑定图片内容坐标系（`0.0–1.0`），随缩放与平移实时对齐，且徽章在屏幕空间保持易读。

---

## 8. 跨端线协议（`AHProtocol`）、远端请求与持久化

### 8.1 iOS ↔ Mac 能力协商
- `AHProtocol` `Caps` 新增 `@OmitFalse public var attachmentAnnotations: Bool`（沿用 `Caps.annotations` 模式）。
- 旧 Mac 未宣称该能力时，iOS 自动隐藏附件与图片标注工具，100% 向后兼容。
- `answer.submit` 新增可选字段 `attachmentAnnotations`（文档条目按 `assetId` / 路径 + `viewMode` + `quote` + `note` + 可选行号/标题；图片条目按 `assetId` 或回复图索引 + `marks[]` 归一化坐标）。
- **跨 Mac 远端请求（Console / Remote）**：复用同一套归一化元数据回传协议，由持有原图的宿主 Mac 本地烘焙。

### 8.2 草稿与历史记录
- **草稿**：跟随现有 per-request 草稿存储，仅保存轻量 JSON 文本与归一化矢量坐标（不落盘大图），切题/切收件箱条目/重连后无损恢复。
- **历史记录**：SQLite 历史表扩展存储附件与图片附注元数据（按现有 `SCHEMA_VERSION` 迁移与 recovery fixture 契约）；Desktop 历史详情窗口与 iOS 历史详情页只读展示分组附注，图片预览支持叠层回显 ①②③ 标记。

---

## 9. 工程分期（实施时一次性端到端交付 P1–P4）

- **P1 · 核心协议与 Rust 本地烘焙引擎**：
  - `src-tauri/src/annotations.rs` 扩展统一数据模型、配额（单文件 50 / 总计 300）与防注入清洗；
  - 新增 `src-tauri/src/image_bake.rs`（EXIF 转正、2560px 长边上限、`#FF3B30` + 白描边、内置 `0–9` 徽章字形、降级策略）；
  - 更新 `src-tauri/src/cli/output.rs`、`show_last.rs`、`mcp/ask.rs`（`# <主路径>` 分组渲染、`[files]` 回复图标注图替换、MCP 标注图内联与去重、`--json` 扩展）及全量 Rust 单测。
- **P2 · Desktop 弹窗预览栏与交互**：
  - `AttachmentMarkdownContent` / 纯文本 / `AttachmentDiffPreview` 接入划词附注（含 `rendered`/`raw` 视图归属、行号与最近标题提取）；
  - `AttachmentImagePreview`（覆盖 AI 图片附件、内联本地图与用户回复图）接入 `浏览｜框选｜箭头｜点标` 工具条、矢量覆盖层、原地输入气泡、连续重排与 `⌘Z` 撤销；
  - 底部附注抽屉统一分组与跨预览自动切换高亮、附件胶囊与回复图角标、草稿持久化与前端 Vitest 回归测试。
- **P3 · iOS 端与 `AHProtocol` 跨端同步**：
  - `AHProtocol` 新增 `Caps.attachmentAnnotations` 与 `attachmentAnnotations` 载荷及跨语言 fixture 测试；
  - iOS `WebMarkdown` 附件划词附注 + `ImageViewers` / 回复图矢量标注覆盖层与工具栏 + 底部汇总抽屉 + 草稿恢复；
  - 联调验证：iOS 在下采样 AVIF 预览图上标注 → 回传归一化元数据 → Mac 在原图上精准烘焙。
- **P4 · 历史记录与只读回显**：
  - SQLite schema 迁移与 recovery fixtures 更新；
  - Desktop 历史窗口与 iOS 历史详情页只读展示分组附注及图片矢量标记叠层；
  - 端到端集成验收（Desktop 独立弹窗 + iPhone Duo 真机折叠/展开实测 + MCP/CLI 实际输出验证）。
