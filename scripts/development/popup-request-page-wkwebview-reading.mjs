import { spawn } from "node:child_process";
import { once } from "node:events";
import { mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { withVite } from "./popup-baseline-browser.mjs";

const here = fileURLToPath(new URL("../..", import.meta.url));
// Accept another checkout for running the same check against a historical revision.
const root = process.argv[2] ? resolve(process.argv[2]) : here;
const source = join(here, "scripts/popup-request-page-wkwebview-reading.swift");
const temp = await mkdtemp(join(tmpdir(), "popup-wkwebview-reading-"));
const binary = join(temp, "reading");
const abort = new AbortController();
const interrupt = () => abort.abort();
process.once("SIGINT", interrupt);
process.once("SIGTERM", interrupt);

async function run(command, args) {
  const child = spawn(command, args, { stdio: "inherit", signal: abort.signal });
  const [code, signal] = await once(child, "close");
  return code ?? (signal === "SIGINT" ? 130 : 1);
}

try {
  const compile = await run("xcrun", ["swiftc", "-parse-as-library", source, "-o", binary]);
  if (compile !== 0) throw new Error("Could not compile the WKWebView reading check");
  process.exitCode = await withVite(root, base => run(binary, [base]));
} catch (error) {
  console.error(error.message);
  process.exitCode = 1;
} finally {
  process.removeListener("SIGINT", interrupt);
  process.removeListener("SIGTERM", interrupt);
  await rm(temp, { recursive: true, force: true });
}
