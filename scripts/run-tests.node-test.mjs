import assert from "node:assert/strict";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import test from "node:test";
import { runJobs } from "./run-tests.mjs";

const node = (name, source) => ({ name, args: ["-e", source] });

function collect() {
  const chunks = [];
  return { write: chunk => chunks.push(String(chunk)), text: () => chunks.join("") };
}

test("a failing job is reported with its status and its output, and the others still run", async () => {
  const out = collect();
  const results = await runJobs([
    node("good", "console.log('good output')"),
    node("bad", "console.error('bad output'); process.exit(3)"),
  ], { write: out.write });
  assert.deepEqual(results, [{ name: "good", status: 0 }, { name: "bad", status: 3 }]);
  assert.match(out.text(), /=== good: passed in [\d.]+ s ===\ngood output\n/);
  assert.match(out.text(), /=== bad: FAILED in [\d.]+ s ===\nbad output\n/);
});

test("a job that cannot be started fails instead of vanishing", async () => {
  const out = collect();
  const results = await runJobs([node("missing", "")], { cwd: path.join(tmpdir(), "askhuman-run-tests-no-such-dir"), write: out.write });
  assert.deepEqual(results, [{ name: "missing", status: 1 }]);
  assert.match(out.text(), /=== missing: FAILED/);
});

test("jobs run side by side, and one job's output is not split by another's", async () => {
  const dir = mkdtempSync(path.join(tmpdir(), "askhuman-run-tests-"));
  try {
    const flag = JSON.stringify(path.join(dir, "flag"));
    const out = collect();
    // The first job only passes once the second has started; run one after the other, it would give up.
    const results = await runJobs([
      node("waits", `
        const fs = require("node:fs");
        const give_up = Date.now() + 20000;
        console.log("waits 1");
        while (!fs.existsSync(${flag})) {
          if (Date.now() > give_up) process.exit(1);
          Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, 20);
        }
        console.log("waits 2");
      `),
      node("starts", `require("node:fs").writeFileSync(${flag}, ""); console.log("starts 1"); console.log("starts 2");`),
    ], { write: out.write });
    assert.deepEqual(results.map(result => result.status), [0, 0]);
    assert.match(out.text(), /waits 1\nwaits 2\n/);
    assert.match(out.text(), /starts 1\nstarts 2\n/);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});
