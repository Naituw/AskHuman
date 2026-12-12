// Which binary install.sh installs (the one cargo reports), and the size budget of the local-install build directory.

import assert from "node:assert/strict";
import {
  mkdirSync, readFileSync, statSync, utimesSync,
} from "node:fs";
import path from "node:path";
import test from "node:test";
import {
  assertNoStage, assertSuccess, duStub, executable, fixture, MIB, newBinary, oldBinary, recordingCargo, unixOnly,
} from "./install-unix-fixture.mjs";

// --- which binary is installed ---

test("installs the executable cargo reports when the target directory was moved", unixOnly, t => {
  const f = fixture(t);
  // The incident: CARGO_TARGET_DIR sent the build elsewhere while an older build still sat where
  // the repository layout would put it, and the installer took that older one without any error.
  executable(path.join(f.repo, "src-tauri/target/local-install/AskHuman"), "#!/bin/sh\n# older build\nexit 0\n");
  const moved = path.join(f.repo, "moved-target/local-install/AskHuman");
  mkdirSync(path.dirname(moved), { recursive: true });
  executable(moved, newBinary);
  const result = f.run({ TEST_CARGO_ARTIFACT: moved });
  assertSuccess(result);
  assert.equal(readFileSync(f.target, "utf8"), newBinary + "# signed\n");
  assert.ok(result.stdout.includes(`编译产物: ${moved}`), result.stdout);
  assertNoStage(f);
});

test("an artifact older than the build is installed when cargo reports it", unixOnly, t => {
  const f = fixture(t);
  // cargo leaves the file untouched when nothing changed, so the installer must not compare ages.
  utimesSync(path.join(f.repo, "src-tauri/target/local-install/AskHuman"), new Date(0), new Date(0));
  assertSuccess(f.run());
  assert.equal(readFileSync(f.target, "utf8"), newBinary + "# signed\n");
  assertNoStage(f);
});

test("stops without touching the install when cargo reports no AskHuman executable", unixOnly, t => {
  const f = fixture(t);
  const oldInode = statSync(f.target).ino;
  // A file sits at the usual path, but nothing says it came from this build.
  const result = f.run({ TEST_CARGO_ARTIFACT: "" });
  assert.equal(result.error, undefined);
  assert.notEqual(result.status, 0);
  assert.match(result.stderr, /cargo 没有报告 AskHuman 的可执行文件/);
  assert.equal(statSync(f.target).ino, oldInode);
  assert.equal(readFileSync(f.target, "utf8"), oldBinary);
  assert.equal(readFileSync(f.state, "utf8"), "source=previous\ninstalled=previous\n");
  assertNoStage(f);
});

test("a failed cargo build stops the install with cargo's exit status", unixOnly, t => {
  const f = fixture(t, { stubs: { cargo: "#!/bin/sh\nexit 7\n" } });
  const result = f.run();
  assert.equal(result.status, 7);
  assert.equal(readFileSync(f.target, "utf8"), oldBinary);
  assertNoStage(f);
});

test("cargo is asked for JSON messages so the artifact path can be read back", unixOnly, t => {
  const f = fixture(t, { stubs: { cargo: recordingCargo } });
  assertSuccess(f.run());
  assert.ok(f.cargoCalls().includes(
    "build --profile local-install --manifest-path src-tauri/Cargo.toml --features custom-protocol "
    + "--message-format=json-render-diagnostics"), f.cargoCalls().join("\n"));
});

// --- target/ cache budgets ---

test("the main checkout keeps the standard 4 GiB local-install budget", unixOnly, t => {
  const f = fixture(t, {
    checkout: "main",
    stubs: {
      cargo: recordingCargo,
      du: duStub([{ match: "target/local-install", first: 3584 * MIB, after: 3584 * MIB }]),
    },
  });
  assertSuccess(f.run());
  assert.equal(f.cargoCalls().some(call => call.startsWith("clean")), false);
  assert.equal(f.cacheLines().some(line => line.includes("budget:")), false);
});

test("a linked worktree gets the tighter 3 GiB budget and the package cleanup is logged", unixOnly, t => {
  const f = fixture(t, {
    checkout: "worktree",
    stubs: {
      cargo: recordingCargo,
      du: duStub([{ match: "target/local-install", first: 3584 * MIB, after: 1000 * MIB }]),
    },
  });
  const result = f.run();
  assertSuccess(result);
  assert.deepEqual(f.cargoCalls().filter(call => call.startsWith("clean")),
    ["clean --manifest-path src-tauri/Cargo.toml -p humaninloop --profile local-install"]);
  assert.match(result.stdout, /超过预算 3072MB（linked worktree）/);
  assert.ok(f.cacheLines().some(line =>
    line.endsWith("budget: local-install 3584MB > 3072MB (linked worktree); package clean -> 1000MB")));
});

test("dependencies that alone exceed the budget escalate to a profile clean", unixOnly, t => {
  const f = fixture(t, {
    checkout: "worktree",
    stubs: {
      cargo: recordingCargo,
      du: duStub([{ match: "target/local-install", first: 3584 * MIB, after: 3300 * MIB }]),
    },
  });
  assertSuccess(f.run());
  assert.deepEqual(f.cargoCalls().filter(call => call.startsWith("clean")), [
    "clean --manifest-path src-tauri/Cargo.toml -p humaninloop --profile local-install",
    "clean --manifest-path src-tauri/Cargo.toml --profile local-install",
  ]);
  assert.ok(f.cacheLines().some(line =>
    line.endsWith("budget: local-install 3584MB > 3072MB (linked worktree); profile clean -> 3300MB")));
});

test("a source tree that is not a git checkout counts as the main checkout", unixOnly, t => {
  const f = fixture(t, {
    checkout: "none",
    stubs: {
      cargo: recordingCargo,
      du: duStub([{ match: "target/local-install", first: 3584 * MIB, after: 3584 * MIB }]),
    },
  });
  assertSuccess(f.run());
  assert.equal(f.cargoCalls().some(call => call.startsWith("clean")), false);
});
