import { readFileSync } from "node:fs";

// Inline `.wasm?inline` imports as base64 data URLs across Vite dev/build, Vitest,
// and the offline iOS WebMarkdown bundle so WASM compiles without network or file:// fetch.
export const inlineWasmDataUrl = {
  name: "inline-wasm-data-url",
  enforce: "pre",
  load(id) {
    const queryIdx = id.indexOf("?");
    if (queryIdx < 0) return null;
    const filePath = id.slice(0, queryIdx);
    if (!filePath.endsWith(".wasm")) return null;
    const params = new URLSearchParams(id.slice(queryIdx + 1));
    if (!params.has("inline")) return null;
    this?.addWatchFile?.(filePath);
    const base64 = readFileSync(filePath).toString("base64");
    return `export default ${JSON.stringify(`data:application/wasm;base64,${base64}`)};`;
  },
};
