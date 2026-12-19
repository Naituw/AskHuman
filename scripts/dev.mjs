import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { runAsk, runWorker, worktreeRoot } from "./development/runtime.mjs";
import { configureFixture, fixtureFlag, targetEnvironment } from "./development/context.mjs";

const usage = `Usage: node scripts/dev.mjs <operation> [--worktree <absolute-path>] [options]

  mcp                               Start the project MCP server over stdio
  ask [--delivery <mode>] -- <text> Send a verification question
  ask --resume <verification-id>    Read a previous result without asking again
  ui                                Open the Dev workbench
  session <agent> [--task <text>] [--prepare-only | --stdio]
                                    Start a test session (--stdio runs in this terminal)
  status                            Show Dev instance status

Delivery modes are local, local-only, remote, and channels.
The worktree defaults to the checkout containing this script.`;

export async function main(args) {
  if (args[0] === "--development-capabilities") {
    if (args.length !== 1) throw new Error("unexpected controller capability arguments");
    process.stdout.write(JSON.stringify({ systemFixture: 2 }) + "\n");
    return;
  }
  const separator = args.indexOf("--");
  const options = separator < 0 ? args : args.slice(0, separator);
  if (options[0] === "help" || options.includes("--help") || options.includes("-h")) {
    process.stdout.write(usage + "\n");
    return;
  }
  if (args[0] === fixtureFlag) {
    if (!args[1]) throw new Error("System fixture prefix requires an account directory");
    configureFixture(args[1]); args.splice(0, 2);
  } else if (process.env[targetEnvironment]) {
    const inherited = JSON.parse(process.env[targetEnvironment]);
    if (inherited.version === 2 || Object.hasOwn(inherited, "fixture")) {
      throw new Error("an inherited System fixture requires the explicit controller fixture prefix");
    }
  }
  const operation = args.shift();
  const rootIndex = args.indexOf("--worktree");
  const rootArgument = rootIndex < 0 ? path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..") : args[rootIndex + 1];
  if (!rootArgument) throw new Error("--worktree requires an absolute path");
  if (rootIndex >= 0) args.splice(rootIndex, 2);
  const root = worktreeRoot(rootArgument);
  if (operation === "mcp") {
    if (args.length) throw new Error("unexpected project MCP arguments");
    const { startMcp } = await import("./development/mcp.mjs");
    startMcp(root);
    return;
  }
  if (operation === "ask") {
    const input = { worktree: root };
    for (const [flag, key] of [["--delivery", "delivery"], ["--resume", "resume"]]) {
      const index = args.indexOf(flag);
      if (index >= 0) {
        if (!args[index + 1]) throw new Error(`${flag} requires a value`);
        input[key] = args[index + 1]; args.splice(index, 2);
      }
    }
    if (args[0] === "--") args.shift();
    if (args.length > 1) throw new Error("CLI verification takes one message; use project dev_ask for structured questions");
    input.message = args[0];
    const controller = new AbortController();
    const cancel = () => controller.abort();
    process.once("SIGINT", cancel); process.once("SIGTERM", cancel);
    let result;
    try { result = await runAsk(root, input, controller.signal); }
    finally { process.removeListener("SIGINT", cancel); process.removeListener("SIGTERM", cancel); }
    process.stdout.write(result.stdout);
    process.stderr.write(result.stderr);
    process.exitCode = result.code ?? 1;
    return;
  }
  if (["ui", "session", "status"].includes(operation)) {
    const native = operation === "ui" ? ["dev", "ui", "--worktree", root]
      : operation === "session" ? ["dev", "session", ...args, "--worktree", root]
      : ["dev", "status"];
    const result = await runWorker(root, native, { inheritStdio: operation === "session" && args.includes("--stdio") });
    process.stdout.write(result.stdout); process.stderr.write(result.stderr);
    process.exitCode = result.code ?? 1;
    return;
  }
  throw new Error(usage);
}

// Node resolves symlinks for the entry module, so compare real paths (a worktree under /tmp is behind a symlink).
if (process.argv[1] && fs.realpathSync(process.argv[1]) === fileURLToPath(import.meta.url)) {
  main(process.argv.slice(2)).catch((error) => { console.error(error.message); process.exitCode = 1; });
}
