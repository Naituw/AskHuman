// What install.sh records and cleans around a build: the cache log, the toolchain, Swift module caches, cargo-sweep, and the
// machine-health guard.

import assert from "node:assert/strict";
import {
  existsSync, mkdirSync, writeFileSync,
} from "node:fs";
import path from "node:path";
import test from "node:test";
import {
  assertSuccess, duStub, fixture, MIB, recordingCargo, SHARED_CACHE, unixOnly,
} from "./install-unix-fixture.mjs";

test("RUSTC_BOOTSTRAP from the calling shell is ignored for the build and logged", unixOnly, t => {
  const f = fixture(t, { stubs: { cargo: recordingCargo } });
  const result = f.run({ RUSTC_BOOTSTRAP: "1" });
  assertSuccess(result);
  assert.equal(f.cargoBuildEnv(), "<unset>");
  assert.match(result.stderr, /RUSTC_BOOTSTRAP=1/);
  assert.ok(f.cacheLines().some(line => line.endsWith("env: RUSTC_BOOTSTRAP=1 was set; unset for this build")));

  // Set but empty still changes the fingerprint of the build scripts that track it.
  const empty = fixture(t, { stubs: { cargo: recordingCargo } });
  assertSuccess(empty.run({ RUSTC_BOOTSTRAP: "" }));
  assert.equal(empty.cargoBuildEnv(), "<unset>");
  assert.ok(empty.cacheLines().some(line => line.includes("env: RUSTC_BOOTSTRAP= was set")));

  const clean = fixture(t, { stubs: { cargo: recordingCargo } });
  const quiet = clean.run();
  assertSuccess(quiet);
  assert.doesNotMatch(quiet.stderr, /RUSTC_BOOTSTRAP/);
  assert.equal(clean.cacheLines().some(line => line.includes("env:")), false);
});

test("the cache log keeps only its newest 200 lines", unixOnly, t => {
  const f = fixture(t, { stubs: { cargo: recordingCargo } });
  mkdirSync(path.dirname(f.cacheLog), { recursive: true });
  writeFileSync(f.cacheLog,
    Array.from({ length: 250 }, (_, i) => `2026-01-01T00:00:00+0000 old entry ${i + 1}\n`).join(""));
  assertSuccess(f.run({ RUSTC_BOOTSTRAP: "1" }));
  const lines = f.cacheLines();
  assert.equal(lines.length, 200);
  assert.equal(lines.some(line => line.endsWith("old entry 1")), false);
  assert.ok(lines.some(line => line.includes("env: RUSTC_BOOTSTRAP=1")));
});

test("the toolchain is logged when it first appears and whenever it changes", unixOnly, t => {
  const f = fixture(t, {
    stubs: {
      cargo: recordingCargo,
      rustc: '#!/bin/sh\necho "rustc $TEST_RUSTC_VERSION (test)"\n',
      xcrun: "#!/bin/sh\necho 99.0\n",
    },
  });
  const toolchainLines = () => f.cacheLines().filter(line => line.includes(" toolchain: "));
  assertSuccess(f.run({ TEST_RUSTC_VERSION: "1.0.0" }));
  assert.equal(toolchainLines().length, 1);
  assert.ok(toolchainLines()[0].endsWith("toolchain: rustc 1.0.0 (test) | macosx-sdk 99.0"));
  assertSuccess(f.run({ TEST_RUSTC_VERSION: "1.0.0" }));
  assert.equal(toolchainLines().length, 1);
  assertSuccess(f.run({ TEST_RUSTC_VERSION: "1.0.1" }));
  assert.equal(toolchainLines().length, 2);
  assert.ok(toolchainLines()[1].endsWith("toolchain: rustc 1.0.1 (test) | macosx-sdk 99.0"));
});

test("per-build Swift module caches from the old layout are removed, the shared one stays", unixOnly, t => {
  const f = fixture(t, { stubs: { cargo: recordingCargo } });
  const legacy = path.join(f.repo, "src-tauri/target/local-install/build/humaninloop-abc/out/swift-module-cache");
  const shared = path.join(f.repo, SHARED_CACHE);
  for (const dir of [legacy, shared]) {
    mkdirSync(dir, { recursive: true });
    writeFileSync(path.join(dir, "module.pcm"), "x");
  }
  assertSuccess(f.run());
  assert.equal(existsSync(legacy), false);
  assert.equal(existsSync(path.join(shared, "module.pcm")), true);
  assert.equal(f.cacheLines().filter(line => line.includes("migrate: removed 1 per-build")).length, 1);

  assertSuccess(f.run());
  assert.equal(f.cacheLines().filter(line => line.includes("migrate:")).length, 1);
});

test("an oversized shared Swift module cache is removed and logged", unixOnly, t => {
  const f = fixture(t, {
    stubs: {
      cargo: recordingCargo,
      du: duStub([{ match: "target/swift-module-cache", first: 900 * MIB, after: 900 * MIB }]),
    },
  });
  const shared = path.join(f.repo, SHARED_CACHE);
  mkdirSync(shared, { recursive: true });
  writeFileSync(path.join(shared, "module.pcm"), "x");
  assertSuccess(f.run());
  assert.equal(existsSync(shared), false);
  assert.ok(f.cacheLines().some(line =>
    line.endsWith("budget: swift-module-cache 900MB > 768MB; removed, rebuilt by the next build")));
});

test("cargo-sweep results are logged only when something was cleaned", unixOnly, t => {
  const nothing = fixture(t, { stubs: { cargo: recordingCargo } });
  assertSuccess(nothing.run({ TEST_SWEEP_OUTPUT: '[INFO] Cleaned nothing from "/x/target"' }));
  assert.equal(nothing.cacheLines().some(line => line.includes("sweep:")), false);

  const cleaned = fixture(t, { stubs: { cargo: recordingCargo } });
  assertSuccess(cleaned.run({ TEST_SWEEP_OUTPUT: '[INFO] Cleaned 1.50 GiB from "/x/target"' }));
  assert.ok(cleaned.cacheLines().some(line => line.endsWith("sweep: cargo sweep --time 7 cleaned 1.50 GiB")));
});

test("install.sh aborts before compiling when machine-health exits 2 and honors opt-out", unixOnly, t => {
  const f = fixture(t, { stubs: { cargo: recordingCargo } });
  writeFileSync(
    path.join(f.repo, "scripts/machine-health.mjs"),
    'console.log("machine-health: thrashing"); process.exit(2);\n'
  );
  // Explicitly clear CI so the test exercises the interactive local path inside CI runners too.
  const blocked = f.run({ CI: "" });
  assert.equal(blocked.status, 2);
  assert.match(blocked.stdout, /machine-health: thrashing/);
  assert.equal(existsSync(f.cargoLog), false);

  const ciSkipped = f.run({ CI: "true" });
  assertSuccess(ciSkipped);

  const bypassed = f.run({ CI: "", ASKHUMAN_SKIP_MACHINE_HEALTH: "1" });
  assertSuccess(bypassed);
});
