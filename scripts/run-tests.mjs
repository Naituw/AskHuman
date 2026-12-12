#!/usr/bin/env node
// Runs the frontend tests (vitest) and the script tests (node --test) side by side. Neither reads
// what the other leaves behind, and each needs minutes of its own, so one after the other only adds
// the two up. A job's output is held until the job ends and then printed whole, so the two never
// interleave; the exit status is non-zero when either job failed.

import { spawn } from "node:child_process";
import { readdirSync } from "node:fs";
import { createRequire } from "node:module";
import path from "node:path";
import { fileURLToPath } from "node:url";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const children = new Set();

// Runs each job (a `node` command line) at once and resolves, when all have ended, with each job's
// name and exit status. `write` receives every job's output as a whole, after the job ended.
export function runJobs(jobs, { cwd = root, env = process.env, write = chunk => process.stdout.write(chunk) } = {}) {
  return Promise.all(jobs.map(({ name, args }) => new Promise(resolve => {
    const started = Date.now();
    const output = [];
    let ended = false;
    const finish = (status, note = "") => {
      // A job that failed to start reports an error and may then report a close as well.
      if (ended) return;
      ended = true;
      const seconds = ((Date.now() - started) / 1000).toFixed(1);
      write(`\n=== ${name}: ${status === 0 ? "passed" : "FAILED"} in ${seconds} s${note} ===\n`);
      write(Buffer.concat(output));
      resolve({ name, status });
    };
    const child = spawn(process.execPath, args, { cwd, env, stdio: ["ignore", "pipe", "pipe"] });
    children.add(child);
    child.stdout.on("data", chunk => output.push(chunk));
    child.stderr.on("data", chunk => output.push(chunk));
    child.on("error", error => {
      children.delete(child);
      output.push(Buffer.from(`${error.stack ?? error}\n`));
      finish(1);
    });
    child.on("close", (code, signal) => {
      children.delete(child);
      finish(code ?? 1, signal ? ` (${signal})` : "");
    });
  })));
}

function main() {
  const require = createRequire(import.meta.url);
  const vitestPackage = require.resolve("vitest/package.json");
  const vitestEntry = path.join(path.dirname(vitestPackage), require(vitestPackage).bin.vitest);
  // Named one by one: `node --test` would expand a glob itself, but only from Node 21 on.
  const scriptTests = readdirSync(path.join(root, "scripts"))
    .filter(name => name.endsWith(".node-test.mjs"))
    .sort()
    .map(name => path.join("scripts", name));
  const jobs = [
    { name: "vitest", args: [vitestEntry, "run"] },
    { name: "script tests", args: ["--test", "--test-reporter=spec", ...scriptTests] },
  ];
  // The jobs write to a pipe, which would switch their colors off.
  const env = process.stdout.isTTY && !process.env.NO_COLOR ? { ...process.env, FORCE_COLOR: "1" } : process.env;

  for (const signal of ["SIGINT", "SIGTERM"]) {
    process.on(signal, () => {
      for (const child of children) child.kill(signal);
    });
  }
  return runJobs(jobs, { env }).then(results => {
    const failed = results.filter(result => result.status !== 0).map(result => result.name);
    if (failed.length > 0) console.error(`\nFailed: ${failed.join(", ")}`);
    process.exitCode = failed.length > 0 ? 1 : 0;
  });
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) await main();
