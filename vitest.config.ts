import { defaultInclude, defineConfig } from "vitest/config";
import vue from "@vitejs/plugin-vue";
import { inlineWasmDataUrl } from "./scripts/vite-inline-wasm.mjs";

export default defineConfig({
  plugins: [inlineWasmDataUrl, vue()],
  test: {
    // A file that needs no DOM starts with `// @vitest-environment node` and skips building a jsdom window, about 0.7 CPU-seconds
    // a file. One that turns out to need the DOM fails at once with "document is not defined": give it `@vitest-environment jsdom`.
    environment: "jsdom",
    setupFiles: ["src/i18n/vitest.setup.ts"],
    // Discover frontend tests only, even when build artifacts contain source copies.
    include: defaultInclude.map((pattern) => `src/${pattern}`),
  },
});
