// Built-in historical bad cases, edge cases, viewport presets, and external fixture loader
// for the AskHuman Markdown table layout visual showcase & diff lab.

import { readFileSync } from "node:fs";
import path from "node:path";

export const PRESET_VIEWPORTS = [
  { width: 358, label: "iPhone 358px", hint: "iPhone portrait body width" },
  { width: 560, label: "Popup 560px", hint: "Default desktop popup width" },
  { width: 613, label: "Screenshot 613px", hint: "Exact desktop popup width from the 2026-12-08 regression" },
  { width: 720, label: "iPad / Duo 720px", hint: "Unfolded Duo / iPad split-view reading width" },
  { width: 930, label: "Wide / Panel 930px", hint: "Wide desktop window or expanded right preview panel" },
];

const SHORT_KEY_TABLE = [
  "| 项目 | 变更与验证结果 |",
  "| --- | --- |",
  "| 桌面端 CSS | `src/styles/controls.css` 为 `.markdown-body table` 增加容器铺满与列宽测量规则，保留单元格最小宽与断词，卡片模式复位 `width: auto; min-width: 0`。 |",
  "| iOS WebMarkdown | `ios/AskHuman/Resources/WebMarkdown/style.css` 同步铺满与卡片模式复位，双端保持完全一致的列宽策略。 |",
  "| 回归校验 | `pnpm test` 全量前端与脚本测试通过，`./scripts/install.sh` 本地安装验收无回归。 |",
].join("\n");

export const BUILTIN_CASES = [
  {
    id: "bc1-two-col-short-long",
    title: "BC #1 · 2-col short key + long prose",
    historyRef: "7794a648 -> db3acb81",
    category: "bad-case",
    description: "Previously locked around ~320px with large right whitespace because cells had max-width: 240px while table lacked min-width: 100%.",
    expectedBehavior: "Fill 100% width; keep col 1 tight at natural width and give col 2 the remaining space.",
    focusViewports: [358, 560, 720, 930],
    markdown: SHORT_KEY_TABLE,
  },
  {
    id: "bc1-list-fractional-width",
    title: "BC #1B · Short key inside a list",
    historyRef: "PR #42 · fractional percentage basis",
    category: "bad-case",
    description: "The iOS list indent leaves a fractional table width. Rounding it up can wrap the iOS WebMarkdown label.",
    expectedBehavior: "Keep the short label on one line at 960px with the default iOS body size.",
    focusViewports: [720, 930, 960],
    markdown: "- Results\n\n" + SHORT_KEY_TABLE.replace(/^/gm, "  "),
  },
  {
    id: "bc2-three-col-short-num-long",
    title: "BC #2 · 3-col medium + tiny count + long summary",
    historyRef: "db3acb81 -> ce63897b",
    category: "bad-case",
    description: "With max-width: 240px active, col 1 bloated to 37% and numeric col 2 bloated to 16% at 930px; removing max-width naively crushed col 1 to ~65px.",
    expectedBehavior: "Pin col 1 (<=28%) and col 2 (~56px), give col 3 the remaining 60–72% width; overflow cleanly on narrow phones.",
    focusViewports: [358, 560, 720, 930],
    markdown: [
      "| 类别 | 仓数 | 仓库与净改动摘要（vs `origin/release_main`） |",
      "| --- | --- | --- |",
      "| **主仓** | 1 | `SampleApp`（领先 19 提交，压缩后 **99 文件，+2274 / -345**，共 **2619 行**，远低于 8000 行上限；含 `build.jsonc`、`ensure_build.sh`/`bootstrap_build.py`、`update_pods`、`xcconfigs/BuildOptimizations`、主仓内置模块高扇出头瘦身与最小侵入守卫） |",
      "| **Metal DSL 子仓** | 2 | `DemoMediaCore`（`1 文件 +10/-1`）、`DemoCameraKit`（`1 文件 +10/-1`，条件 `custom_metal_library`，仅 DemoApp 生效） |",
      "| **高扇出头瘦身 / 防重宏子仓** | 12 | `CoreLibs_SRC`（`-1`）、`SubProjects/GLRenderEngine`（`-1`）、`DemoFeed`（`5 文件 +5`）、`DemoFoundation`（`+1/-1`）、`DemoNews`（`+1`）、`DemoImageUI`（`+1`）、`DemoLiveBiz`（`+2/-2`）、`DemoLiveCore`（`+2/-1`）、`DemoMediaProd`（`+1`）、`DemoCommunity`（`+1`）、`DemoVideoCore`（`+1/-1`）、`DemoTechs`（`+2/-3`） |",
      "| **已撤回零净差异子仓（跳过）** | 7 | `MediaPipeline`、`CDNKit`、`SubProjects/GLRenderer`、`DemoCameraEffectSDK`、`DemoJSEngine`、`DemoMediaEdit`、`DemoVideoMod`（STL PCH 收拢到 `build.jsonc` 后与基线 0 差异，不推） |",
    ].join("\n"),
  },
  {
    id: "bc3-two-col-both-capped",
    title: "BC #3 · 2-col both capped (medium path+CJK vs huge paragraph)",
    historyRef: "ce63897b regression (2026-12-08)",
    category: "bad-case",
    description: "Exact screenshot regression: both cols exceed 240px (~398px vs ~4821px), so computeFitTableColumnWidths returned null and WebKit crushed col 1 to min-width 56px.",
    expectedBehavior: "Keep col 1 readable (~160–200px so Cargo.toml and ./scripts/install.sh do not shatter into 3-char vertical strips) while giving col 2 ~70% width.",
    focusViewports: [560, 613, 720, 930],
    markdown: [
      "| 验证项 | 结果 |",
      "| --- | --- |",
      "| `Cargo.toml` | 已同步依赖版本并通过 `cargo audit` 与 workspace 构建检查。 |",
      "| `./scripts/install.sh` + 新装二进制实机 6 阶段端到端验证 | 通过：<br>① Node 5-pipe（复现 `ZshState` `fd 3/4` 打开）执行 `AskHuman __bg` `start` 仅耗时 52ms（彻底消除 5s 挂死）；<br>② `__bg wait --until` 事件唤醒与 `status` 增量游标工作正常；<br>③ 实机 `preToolUse` 放行同步/fork-join `wait`、拦截原生 `BackgroundShell` 与未收口 `&` 逃逸；<br>④ 实机 `__stop-hook` 在 `transcript_path: null` 下成功解析 `.grok/agent-host-daemon` 流水并确定性清理存活 `__bg` 后台进程；<br>⑤ 实机 B1+ 合成唤醒在首跳 `preToolUse` 与 `--whats-next` 均静默短路；<br>⑥ 本机运行的 Cursor `3.33.23`（PID `86183`）在 `~/.askhuman/state/cursor-desktop/status.json` 中已报告 `\"active\": true, \"phase\": \"active\", \"surface\": \"molten\", \"cursorVersions\": [\"3.33.23\"], \"error\": null`，不再刷屏报错。 |",
    ].join("\n"),
  },
  {
    id: "bc4-three-col-short-two-capped",
    title: "BC #4 · 3-col tiny status + 2 capped cols (medium + huge)",
    historyRef: "ce63897b derivative",
    category: "bad-case",
    description: "With 1 uncapped col and 2 capped cols, leaving both capped cols auto lets WebKit crush the medium col down to 56px against the huge paragraph.",
    expectedBehavior: "Pin status at ~56px, keep col 2 readable (~160–210px), give col 3 the remaining width.",
    focusViewports: [613, 720, 930],
    markdown: [
      "| 状态 | 验证项 | 详细结果 |",
      "| --- | --- | --- |",
      "| 通过 | `Cargo.toml` | 已同步依赖版本并通过 workspace 构建与安全检查。 |",
      "| 通过 | `./scripts/install.sh` + 新装二进制实机 6 阶段端到端验证 | 通过：① Node 5-pipe（复现 `ZshState` `fd 3/4` 打开）执行 `AskHuman __bg` `start` 仅耗时 52ms；② `__bg wait --until` 事件唤醒与 `status` 增量游标工作正常；③ 实机 `preToolUse` 放行同步/fork-join `wait`、拦截原生 `BackgroundShell` 与未收口 `&` 逃逸；④ 实机 `__stop-hook` 在 `transcript_path: null` 下成功解析 `.grok/agent-host-daemon` 流水并确定性清理存活 `__bg` 后台进程；⑤ 实机 B1+ 合成唤醒在首跳 `preToolUse` 与 `--whats-next` 均静默短路；⑥ 本机运行的 Cursor `3.33.23` 已正常上报 active 状态，不再刷屏报错。 |",
    ].join("\n"),
  },
  {
    id: "bc5a-boundary-below-240",
    title: "BC #5A · Threshold continuity (col 1 just below cap ~215px)",
    historyRef: "240px cap boundary pair (below)",
    category: "edge",
    pairId: "boundary-240",
    pairRole: "below",
    description: "Paired with BC #5B: col 1 sits just below the 240px / 16em cap so it is classified as uncapped.",
    expectedBehavior: "No sudden cliff drop when a few characters push col 1 across the 240px cap in BC #5B.",
    focusViewports: [560, 613, 720, 930],
    markdown: [
      "| 验证项 | 详细说明 |",
      "| --- | --- |",
      "| `./scripts/install.sh` 验证 | 本条用于对比跨 240px 阈值连续性：右列放置足够长的多阶段验证报告文本，用来检测当左列从略低于 240px 上限增加几个字变成刚超过 240px 上限时，左列渲染宽度是否平滑过渡，而不是出现从 171px 瞬间暴跌到 56px 的悬崖式跳变；补充额外说明文字确保右列自然宽度达到数千像素级别，充分放大 WebKit 线性分配偏差以便准确检出。 |",
    ].join("\n"),
  },
  {
    id: "bc5b-boundary-above-240",
    title: "BC #5B · Threshold continuity (col 1 just above cap ~285px)",
    historyRef: "240px cap boundary pair (above)",
    category: "edge",
    pairId: "boundary-240",
    pairRole: "above",
    description: "Paired with BC #5A: adding a few chars pushes col 1 just past the 240px / 16em cap into the all-capped regime.",
    expectedBehavior: "Col 1 width should stay close to BC #5A (<=30% change), never cliff-dropping to 56px.",
    focusViewports: [560, 613, 720, 930],
    markdown: [
      "| 验证项 | 详细说明 |",
      "| --- | --- |",
      "| `./scripts/install.sh` 实机六阶段全链路验证 | 本条用于对比跨 240px 阈值连续性：右列放置足够长的多阶段验证报告文本，用来检测当左列从略低于 240px 上限增加几个字变成刚超过 240px 上限时，左列渲染宽度是否平滑过渡，而不是出现从 171px 瞬间暴跌到 56px 的悬崖式跳变；补充额外说明文字确保右列自然宽度达到数千像素级别，充分放大 WebKit 线性分配偏差以便准确检出。 |",
    ].join("\n"),
  },
  {
    id: "bc6-two-col-equal-long",
    title: "BC #6 · 2-col equal-length long prose",
    historyRef: "db3acb81 verification",
    category: "edge",
    description: "Two columns of roughly equal multi-line prose.",
    expectedBehavior: "Overflow into horizontal scroll + toolbar on 358px iPhone; balance near 50/50 on desktop and wide screens.",
    focusViewports: [358, 560, 720, 930],
    markdown: [
      "| 方案 A | 方案 B |",
      "| --- | --- |",
      "| 折叠外屏下两列长文总理想宽超出容器时，自动进入横向滚动并显示顶栏（卡片 / 展开 / 复制），不会把两列硬压成极窄细条，同时保留完整可读行宽与顺畅滚动。 | 展开内屏（大屏 720pt）及桌面宽窗下总理想宽小于容器宽，自动按均衡比例铺满整行，无右侧大块留白，两列换行高度接近且视觉对称。 |",
    ].join("\n"),
  },
  {
    id: "bc7-tiny-key-long-desc",
    title: "BC #7 · Tiny index + short tag + long summary",
    historyRef: "ce63897b iOS verification",
    category: "bad-case",
    description: "Very short ID and platform columns paired with a longer summary column.",
    expectedBehavior: "Keep # and platform columns tight (~56px) even on 930px wide screens; give summary column >80% width.",
    focusViewports: [358, 560, 720, 930],
    markdown: [
      "| # | 端 | 变更摘要 |",
      "| --- | --- | --- |",
      "| 1 | Mac | `src/styles/controls.css` + `src/lib/wideBlocks.ts` + `src/lib/inlineWideBlocks.ts` + `InlineBlockTable.vue` 统一接入列宽测量与 `<colgroup>` 分配 |",
      "| 2 | iOS | `WebMarkdown/style.css` + `WebMarkdown/render.js` 同步最小列宽与未溢出铺满规则，确保极短编号列不再虚胖占 15% 以上 |",
    ].join("\n"),
  },
  {
    id: "bc8-all-short-compact",
    title: "BC #8 · All-short compact table",
    historyRef: "db3acb81 / ce63897b verification",
    category: "edge",
    description: "Every column is well below the 240px cap (no capped columns).",
    expectedBehavior: "Stretch cleanly to 100% width with natural proportions and zero unnecessary wrapping.",
    focusViewports: [358, 560, 720, 930],
    markdown: [
      "| 阶段 | 耗时 | 状态 |",
      "| --- | --- | --- |",
      "| 桌面端 | 1.2s | 通过 |",
      "| iOS | 0.6s | 通过 |",
      "| 脚本单测 | 0.4s | 通过 |",
    ].join("\n"),
  },
  {
    id: "bc9-wide-barely-capped",
    title: "BC #9 · Wide viewport barely-capped (~265px) vs mega paragraph",
    historyRef: "water-filling cap edge case",
    category: "edge",
    description: "On 930px screens, a col just over 240px (~265px) must neither collapse to 56px nor bloat to 465px (50% equal split).",
    expectedBehavior: "Cap col 1 at or below its true uncapped width (~265px) so there is zero empty whitespace waste, and give col 2 the rest.",
    focusViewports: [613, 720, 930],
    markdown: [
      "| 模块路径 | 变更说明 |",
      "| --- | --- |",
      "| `src/lib/inlineWideBlocks.ts` (fit layout) | 本列包含非常长的详细变更说明，用于测试宽屏（930px）下当左列真实单行宽仅约 265px（刚刚超过 240px 封顶线）而右列长达数千像素时，算法是否既不会像纯 auto 那样把左列压成 56px，也不会像简单 50/50 均分那样把左列白白撑到 465px 留出近一半空白，而是通过 <= u_i 水桶上限把左列精确控在自身单行宽以内，把其余约 660px 全部让给右列长段落高效阅读。 |",
    ].join("\n"),
  },
  {
    id: "bc10-wide-multi-col",
    title: "BC #10 · Wide 6-col table (overflow, toolbar, sticky col, card)",
    historyRef: "7794a648 / 8c2c05f2",
    category: "overflow",
    description: "Wide multi-column table exercising horizontal overflow, .blk-bar controls, sticky first column, and card-view reset.",
    expectedBehavior: "Overflow with .blk-bar and sticky col 1 at 358–720px; never crush columns below readable width; card toggle resets layout cleanly.",
    focusViewports: [358, 560, 720, 930],
    markdown: [
      "| Module | Platform | File Path | Strategy | Overflow | Notes |",
      "| --- | --- | --- | --- | --- | --- |",
      "| `inlineWideBlocks` | Desktop | `src/lib/inlineWideBlocks.ts` | Batched prepare/read/commit with colgroup pinning | Horizontal scroll + `.blk-bar` + sticky col 1 | Pure SVG icon buttons with 0px sticky pinning |",
      "| `WebMarkdown` | iOS | `ios/AskHuman/Resources/WebMarkdown/render.js` | Mirrors `computeFitTableColumnWidths` in WKWebView | Scroll + card mode + fullscreen viewer | Strips injected colgroup on expand snapshot |",
      "| `InlineBlockTable` | Desktop | `src/views/popup/InlineBlockTable.vue` | Shares `measureTableFit` inside right preview panel | Re-measures via border-box ResizeObserver | Syncs widths after commit to avoid loops |",
    ].join("\n"),
  },
  {
    id: "bc11-unbroken-code-url",
    title: "BC #11 · Long unbroken code paths & URLs mixed with CJK",
    historyRef: "word-break / overflow-wrap edge case",
    category: "edge",
    description: "Long slash-separated paths and URLs have overflow-wrap: anywhere, so min-content collapses to 1 char unless protected.",
    expectedBehavior: "Code paths stay readable (~180–260px) without exploding table width or collapsing to 3-char vertical slivers.",
    focusViewports: [358, 560, 613, 930],
    markdown: [
      "| 文件与链接 | 影响范围与回归说明 |",
      "| --- | --- |",
      "| `crates/askhuman-daemon/src/channels/ios_relay/multiplex_handler.rs` | 处理长无空格文件路径与长链接 https://github.com/naituw/humaninloop/blob/main/docs/architecture-invariants.md 时，需确保 `overflow-wrap: anywhere` 仅在合理列宽下折行，而不会因为 `min-content` 坍缩导致左列被压成 56px 竖条；同时在窄屏（358px）下能够优雅折行或触发横向滚动，不破坏外层消息气泡容器边界。 |",
    ].join("\n"),
  },
  {
    id: "bc12-attachment-edges",
    title: "BC #12 · Markdown attachment table edges",
    historyRef: "d4ffd1d9 → 294a5c77",
    category: "bad-case",
    description: "The preview kept its grid when the message table dropped its outer cell padding.",
    expectedBehavior: "Only horizontal rules separate rows. Both the header and the right-aligned values stay clear of vertical borders.",
    focusViewports: [358, 560, 613, 720, 930],
    markdown: [
      "| 项目 | 负责人 | 数量 |",
      "| :--- | --- | ---: |",
      "| 设计稿 | 林晓 | 12 |",
      "| 测试用例 | 陈宇 | 36 |",
    ].join("\n"),
  },
  {
    id: "bc13-four-col-scaled-fit",
    title: "BC #13 · 4-col scaled WebKitGTK fit (zoom / fractional DPI)",
    historyRef: "WebKitGTK AutoTableLayout px col zoom bug",
    category: "bad-case",
    description: "Under WebKit page zoom or fractional GTK DPI (e.g. 144 DPI = 1.5x), fixed px <col> widths under table-layout: auto are over-scaled and crush the lone auto column to 56px.",
    expectedBehavior: "Express fitted <col> widths as container percentages so the lone auto column keeps its remaining share at any zoom/DPI.",
    focusViewports: [560, 720, 930],
    markdown: [
      "| 选项 | 核实到的上游运行时缺口 / 风险 | 成本评估 | 建议 |",
      "| --- | --- | --- | --- |",
      "| `enable` / `package` / `finalPackage` | 无（仅需在文档注明直启 `.SampleApp-wrapped` 会绕过外层 wrapper） | 极低，核心能力 | **保留** |",
      "| `displayWorkaround` | Linux 专用 `SAMPLE_DISABLE_DMABUF=1`（上游未处理 Wayland 渲染异常） | 极低，解决真实痛点 | **保留** |",
    ].join("\n"),
  },
];

/**
 * Load additional table cases from a `.json` or `.md` file.
 * JSON expects an array of `{ id?, title, description?, historyRef?, category?, markdown }`.
 * Markdown splits each heading section containing a GFM pipe table into a separate case.
 */
export function loadExtraCases(filePath) {
  const resolved = path.resolve(filePath);
  const raw = readFileSync(resolved, "utf8");
  const ext = path.extname(resolved).toLowerCase();
  if (ext === ".json") {
    const parsed = JSON.parse(raw);
    const list = Array.isArray(parsed) ? parsed : [parsed];
    return list.map((item, idx) => {
      if (!item || typeof item.markdown !== "string" || !item.markdown.trim()) {
        throw new Error(`Invalid case at index ${idx} in ${filePath}: missing non-empty "markdown" field.`);
      }
      return {
        id: item.id || `ext-${idx + 1}`,
        title: item.title || `External Case #${idx + 1}`,
        historyRef: item.historyRef || path.basename(filePath),
        category: item.category || "external",
        description: item.description || "",
        expectedBehavior: item.expectedBehavior || "",
        focusViewports: Array.isArray(item.focusViewports) ? item.focusViewports : undefined,
        markdown: item.markdown.trim(),
      };
    });
  }

  // Parse Markdown: extract every contiguous GFM table block along with its nearest preceding heading.
  const lines = raw.replace(/\r\n/g, "\n").split("\n");
  const cases = [];
  let heading = path.basename(filePath, ext);
  let i = 0;
  while (i < lines.length) {
    const line = lines[i];
    const hMatch = /^#{1,6}\s+(.+?)\s*$/.exec(line);
    if (hMatch) {
      heading = hMatch[1];
      i += 1;
      continue;
    }
    const next = lines[i + 1] ?? "";
    const isTableStart =
      line.includes("|") &&
      /^\s*\|?(?:\s*:?-{3,}:?\s*\|)+\s*:?-{3,}:?\s*\|?\s*$/.test(next);
    if (isTableStart) {
      const start = i;
      i += 2;
      while (i < lines.length && lines[i].includes("|") && lines[i].trim() !== "") {
        i += 1;
      }
      const idx = cases.length + 1;
      cases.push({
        id: `ext-md-${idx}`,
        title: heading || `External Table #${idx}`,
        historyRef: path.basename(filePath),
        category: "external",
        description: `Loaded from ${path.basename(filePath)} (lines ${start + 1}-${i}).`,
        expectedBehavior: "",
        markdown: lines.slice(start, i).join("\n"),
      });
      continue;
    }
    i += 1;
  }
  if (cases.length === 0) {
    throw new Error(`No Markdown pipe tables found in ${filePath}.`);
  }
  return cases;
}
