import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { defineConfig, type PluginOption } from "vite";
import vue from "@vitejs/plugin-vue";
import { visualizer } from "rollup-plugin-visualizer";
import { preserveMarkedLookbehindDetection } from "./scripts/vite-mermaid";
import { inlineWasmDataUrl } from "./scripts/vite-inline-wasm.mjs";

// Tauri 期望固定端口；前端构建产物输出到 dist/（tauri.conf.json 的 frontendDist）
const host = process.env.TAURI_DEV_HOST;

// 按需分析 bundle 构成：ANALYZE=1 pnpm build → 仓库根 bundle-stats.html（gitignored）。
const analyze = process.env.ANALYZE
  ? [visualizer({ filename: "bundle-stats.html", gzipSize: true }) as PluginOption]
  : [];

// These two modules also supply host parsers used at startup. Give their dynamic imports
// separate module IDs so each side can tree-shake the other side's exports, including
// the large raw script strings that are used only by the iframe bootstrap functions.
const splitSandboxBridges: PluginOption = {
  name: "split-sandbox-bridges",
  apply: "build",
  enforce: "pre",
  resolveId: {
    filter: { id: /^\.\/html(Annotations|Find)$/ },
    handler(source, importer, { kind }) {
      if (kind === "dynamic-import") return this.resolve(source + "?bridge", importer);
    },
  },
};

// Emit Apache-2.0 and MIT license notices for bundled third-party code (@pierre/highlights,
// GitHub Default Primer themes, and T3 Code link-icon palette) into dist/ so Desktop
// distributions ship the required license texts.
const emitThirdPartyNotices: PluginOption = {
  name: "emit-third-party-notices",
  apply: "build",
  generateBundle() {
    const pierre = readFileSync(resolve("ios/AskHuman/Resources/WebMarkdown/LICENSE-pierre.txt"), "utf8").trim();
    const t3 = readFileSync(resolve("ios/AskHuman/Resources/WebMarkdown/LICENSE-t3.txt"), "utf8").trim();
    const mitBody = t3.replace(/^MIT License[\s\S]*?(?=Permission is hereby granted)/, "");
    const source = [
      "AskHuman Desktop Third-Party Notices",
      "====================================",
      "",
      "1. @pierre/highlights & Pierre Trees file icons (Apache-2.0)",
      "------------------------------------------------------------",
      pierre,
      "",
      "2. GitHub Default Syntax Themes (MIT)",
      "-------------------------------------",
      "MIT License",
      "",
      "Copyright (c) 2020 Primer",
      "Zed port Copyright (c) 2025 Pyae Sone Aung",
      "",
      mitBody,
      "",
      "3. T3 Code file icon palette (MIT)",
      "----------------------------------",
      t3,
      "",
    ].join("\n");
    this.emitFile({ type: "asset", fileName: "THIRD-PARTY-NOTICES.txt", source });
  },
};

// Marked (pulled in by Mermaid) detects regexp lookbehind at runtime, but the
// bundler can constant-fold `new RegExp("(?<=…)")` using the build machine and
// emit an unconditional lookbehind for Safari 13. Keep the pattern dynamic so
// Catalina falls back to Marked's non-lookbehind rule as intended.
export default defineConfig({
  plugins: [preserveMarkedLookbehindDetection, inlineWasmDataUrl, splitSandboxBridges, emitThirdPartyNotices, vue(), ...analyze],
  // 前端源码与入口 index.html 都在 src/，故以 src 为 Vite 根目录。
  root: "src",
  // Tauri CLI 通过 env 注入，避免 vite 清屏吞掉 Rust 日志
  clearScreen: false,
  server: {
    port: 5180,
    strictPort: true,
    host: host || false,
    hmr: host
      ? { protocol: "ws", host, port: 5181 }
      : undefined,
    watch: {
      // 不监听 Rust 与 Swift 源码，减少无谓重载
      ignored: ["**/src-tauri/**", "**/Sources/**", "**/target/**"],
    },
  },
  build: {
    // Safari 13.1 = macOS 10.15 Catalina 系统 WebKit 上限。
    // es2021 会留下 ||= / &&= / ??=，在 Catalina WKWebView 里语法错误 → 空白弹窗。
    // 二进制 LC_VERSION_MIN 为 10.13，前端目标需与之对齐。
    target: ["es2019", "safari13"],
    rolldownOptions: {
      input: { index: resolve("src/index.html"), secondary: resolve("src/secondary.html") },
      output: {
        // Keep the popup's static dependencies together by surface. Without these groups
        // each combination of secondary consumers creates another small startup chunk.
        codeSplitting: {
          groups: [
            {
              name: "window",
              tags: ["$initial"],
              // Keep tiny scoped styles with the controls. Sharing the entire inbox
              // stylesheet with the flight window would load the whole workspace there.
              test: id => /SecondaryApp\.vue|macTitlebarDrag\.ts|perf\.ts|plugin-vue:export-helper|modulepreload-polyfill/.test(id)
                || /[\\/](tokens|base|controls|brandBadge|sessionMarks)\.css/.test(id)
                || /[\\/](InboxArrivalNotice|DeviceIcon|TodoClaimBadge|SessionMarkFields)\.vue\?.*\.css$/.test(id),
            },
            {
              name: "common",
              tags: ["$initial"],
              test: /[\\/]node_modules[\\/]|[\\/](platform|todoRefs|shortcut|useInboxNotifications|localImageUrls|useSessionMarks)\.ts$|[\\/](ComposerAttachments|TodoClaimBadge|BrandBadge|SessionMarkFields|MarkLabelPill)\.vue/,
            },
            { name: "inbox", test: /[\\/]inbox(Drop|Workspace)\.ts/ },
            // The device picker in Settings also uses these icons without rendering Markdown.
            { name: "device", test: /[\\/]DeviceIcon\.vue/ },
            {
              name: "messages",
              tags: ["$initial"],
              minShareCount: 2,
              // Pulling in transitive dependencies would also capture the raw iframe scripts.
              includeDependenciesRecursively: false,
              test: /[\\/](lib|components)[\\/]|markdown-link-icons\.css|[\\/]popup[\\/](attachmentPanelContext|InboxRowMenu|sessionTools|SessionToolMenuItems)/,
            },
            {
              name: "settings-ui",
              minShareCount: 2,
              includeDependenciesRecursively: false,
              test: /[\\/]settings[\\/]shell[\\/](S|icons|useTip)|[\\/]settings[\\/](navStatus|agentCard)\.ts/,
            },
          ],
        },
      },
    },
    // 输出到仓库根的 dist/（tauri.conf.json 的 frontendDist=../dist）。
    outDir: "../dist",
    emptyOutDir: true,
    // The bundle loads from disk, so chunk size costs no download. The default 500 kB limit is for
    // network delivery. This is a budget just above the largest chunk today (about 668 kB): a chunk
    // that grows past it warns again.
    chunkSizeWarningLimit: 700,
  },
});
