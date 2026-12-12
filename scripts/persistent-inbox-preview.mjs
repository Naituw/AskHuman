// A dedicated Vite instance keeps the fixture API separate from native window gestures.
import { createServer } from "vite";
import { spawn, spawnSync } from "node:child_process";
import { dirname, delimiter } from "node:path";
import { once } from "node:events";
import { fileURLToPath } from "node:url";

process.chdir(fileURLToPath(new URL("../", import.meta.url)));
const server = await createServer({
  server: { host: "127.0.0.1", port: 5196, strictPort: true, hmr: false, watch: null },
  cacheDir: "node_modules/.vite-inbox-preview",
  optimizeDeps: { exclude: ["@tauri-apps/api"] },
  plugins: [{
    name: "inbox-fixture",
    enforce: "pre",
    transform(code, id) {
      if (!id.includes("/@tauri-apps/api/")) return;
      return code.replaceAll("window.__TAURI_INTERNALS__", "window.__INBOX_FIXTURE__")
        .replaceAll("window.__TAURI_EVENT_PLUGIN_INTERNALS__", "window.__INBOX_FIXTURE_EVENTS__");
    },
  }],
});
await server.listen();
try {
  const toolchain = spawnSync("rustup", ["which", "cargo"], { encoding: "utf8" });
  if (toolchain.status === 0) process.env.PATH = dirname(toolchain.stdout.trim()) + delimiter + process.env.PATH;
  const child = spawn("cargo", ["run", "--manifest-path", "src-tauri/Cargo.toml", "--example", "persistent_inbox_preview"], { stdio: "inherit" });
  const [code] = await once(child, "exit");
  process.exitCode = code ?? 1;
} finally {
  await server.close();
}
