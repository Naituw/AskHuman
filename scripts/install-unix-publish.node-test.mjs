// How install.sh publishes the new binary next to the old one (and, on Darwin, signs it with the right identity).

import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import {
  closeSync, existsSync, lstatSync, mkdirSync, openSync, readFileSync, readdirSync, readlinkSync, rmSync, statSync, symlinkSync,
} from "node:fs";
import path from "node:path";
import test from "node:test";
import {
  assertNoStage, assertSuccess, executable, fixture, newBinary, oldBinary, rustcAvailable, securityStub, unixOnly, usePublisher,
} from "./install-unix-fixture.mjs";

usePublisher();

for (const os of ["Darwin", "Linux"]) {
  // The publisher uses Linux syscalls; Darwin's signing branch can be simulated on any Unix host.
  const nativePublisher = os === "Linux" && process.platform !== "linux";
  test(`${os}: publishing preserves the old open inode and unchanged installs skip replacement`,
    { skip: process.platform === "win32"
      || (nativePublisher && "requires the native Linux publisher")
      || (os === "Linux" && !rustcAvailable && "requires the Rust toolchain") }, t => {
    const f = fixture(t, { os });
    const fd = openSync(f.target, "r");
    try {
      const oldInode = statSync(f.target).ino;
      assertSuccess(f.run());
      assert.notEqual(statSync(f.target).ino, oldInode);
      assert.equal(readFileSync(fd, "utf8"), oldBinary);
      const published = newBinary + (os === "Darwin" ? "# signed\n" : "");
      assert.equal(readFileSync(f.target, "utf8"), published);
      assert.equal(statSync(f.target).mode & 0o777, 0o755);
      assert.match(readFileSync(f.state, "utf8"),
        new RegExp(`installed=${createHash("sha256").update(published).digest("hex")}`));
      assertNoStage(f);

      const installedInode = statSync(f.target).ino;
      const second = f.run({ TEST_FAIL_SIGN: "1" });
      assertSuccess(second);
      assert.match(second.stdout, os === "Linux"
        ? /installed executable unchanged; skipping publication/
        : /已安装二进制内容未变化，跳过复制与签名/);
      assert.equal(statSync(f.target).ino, installedInode);
    } finally {
      closeSync(fd);
    }
  });
}

test("Linux: unchanged install.sh runs reclaim images after process references disappear",
  { skip: process.platform !== "linux" ? "requires Linux" : (!rustcAvailable && "requires the Rust toolchain") }, t => {
  const f = fixture(t, { os: "Linux", linked: true });
  const retained = () => readdirSync(f.targetDir).filter(name => /^\.askhuman-install-\d+-\d+$/.test(name));
  assertSuccess(f.run());
  const [oldName] = retained();
  const proc = path.join(f.repo, "fake-proc");
  const processDir = path.join(proc, "4242");
  mkdirSync(processDir, { recursive: true });
  symlinkSync(path.join(f.targetDir, oldName, "AskHuman"), path.join(processDir, "exe"));

  executable(path.join(f.repo, "src-tauri/target/local-install/AskHuman"), newBinary + "# next build\n");
  assertSuccess(f.run({ ASKHUMAN_INSTALL_PROC_ROOT: proc }));
  assert.equal(retained().length, 2);
  const inode = statSync(f.target).ino;
  const state = readFileSync(f.state, "utf8");
  const held = f.run({ ASKHUMAN_INSTALL_PROC_ROOT: proc });
  assertSuccess(held);
  assert.match(held.stdout, /installed executable unchanged/);
  assert.match(held.stdout, /in use by pid 4242/);
  assert.equal(retained().length, 2);

  rmSync(processDir, { recursive: true });
  const reclaimed = f.run({ ASKHUMAN_INSTALL_PROC_ROOT: proc });
  assertSuccess(reclaimed);
  assert.match(reclaimed.stdout, /installed executable unchanged/);
  assert.match(reclaimed.stdout, /removed unreferenced retained executable/);
  assert.equal(retained().length, 1);
  assert.ok(!retained().includes(oldName));
  assert.equal(statSync(f.target).ino, inode);
  assert.equal(readFileSync(f.state, "utf8"), state);
  assert.equal(lstatSync(f.entry).isSymbolicLink(), true);
  assertNoStage(f);
});

// The fixture's rustc stub copies a prebuilt publisher, so these two tests keep the compile
// invocation and its failure path covered without recompiling on every install.
test("Linux: install.sh compiles the publisher with the expected invocation",
  { skip: process.platform !== "linux" ? "requires Linux" : (!rustcAvailable && "requires the Rust toolchain") }, t => {
  const f = fixture(t, { os: "Linux" });
  assertSuccess(f.run());
  const calls = f.rustcCalls();
  assert.equal(calls.length, 1);
  assert.match(calls[0], /^--edition=2021 /);
  assert.ok(calls[0].includes(` ${path.join(f.repo, "scripts/install-linux.rs")} -o `), calls[0]);
  assert.match(calls[0], / -o .*\/install-linux$/);
});

test("Linux: a publisher compile failure leaves the install untouched", { skip: process.platform !== "linux" }, t => {
  const f = fixture(t, {
    os: "Linux",
    stubs: { rustc: '#!/bin/sh\nif [ "${1:-}" = "-V" ]; then exit 0; fi\nexit 1\n' },
  });
  const oldInode = statSync(f.target).ino;
  const result = f.run();
  assert.equal(result.error, undefined);
  assert.notEqual(result.status, 0);
  assert.equal(statSync(f.target).ino, oldInode);
  assert.equal(readFileSync(f.target, "utf8"), oldBinary);
  assert.equal(readFileSync(f.state, "utf8"), "source=previous\ninstalled=previous\n");
  assertNoStage(f);
});

for (const os of ["Darwin", "Linux"]) {
  const nativePublisher = os === "Linux" && process.platform !== "linux";
  test(`${os}: preserves a relative/absolute symlink chain and replaces its final target`,
    { skip: process.platform === "win32"
      || (nativePublisher && "requires the native Linux publisher")
      || (os === "Linux" && !rustcAvailable && "requires the Rust toolchain") }, t => {
    const f = fixture(t, { linked: true, os });
    const oldInode = statSync(f.target).ino;
    assertSuccess(f.run());
    assert.equal(lstatSync(f.entry).isSymbolicLink(), true);
    assert.equal(readlinkSync(f.entry), "../links/current");
    assert.notEqual(statSync(f.target).ino, oldInode);
    assert.equal(readFileSync(f.entry, "utf8"), newBinary + (os === "Darwin" ? "# signed\n" : ""));
    assert.match(readFileSync(f.state, "utf8"),
      new RegExp(`installed=${createHash("sha256").update(readFileSync(f.target)).digest("hex")}`));
    assertNoStage(f);
    if (os === "Linux") {
      assert.equal(readdirSync(f.targetDir).filter(name => /^\.askhuman-install-\d+-\d+$/.test(name)).length, 1);
      assert.deepEqual(readdirSync(f.bin).filter(name => /^\.askhuman-install-\d+-\d+$/.test(name)), []);
    }

    const installedInode = statSync(f.target).ino;
    assertSuccess(f.run());
    assert.equal(lstatSync(f.entry).isSymbolicLink(), true);
    assert.equal(statSync(f.target).ino, installedInode);
    assertNoStage(f);
  });
}

for (const failure of ["TEST_FAIL_SIGN", "TEST_FAIL_VERIFY"]) {
  test(`${failure}: retains the installed binary and state, and removes staging`, unixOnly, t => {
    const f = fixture(t);
    const oldInode = statSync(f.target).ino;
    const result = f.run({ [failure]: "1" });
    assert.equal(result.error, undefined);
    assert.notEqual(result.status, 0);
    assert.equal(statSync(f.target).ino, oldInode);
    assert.equal(readFileSync(f.target, "utf8"), oldBinary);
    assert.equal(readFileSync(f.state, "utf8"), "source=previous\ninstalled=previous\n");
    assertNoStage(f);
  });
}

test("a first install publishes only after successful verification", unixOnly, t => {
  const f = fixture(t, { fresh: true });
  assert.notEqual(f.run({ TEST_FAIL_VERIFY: "1" }).status, 0);
  assert.equal(existsSync(f.target), false);
  assert.equal(existsSync(f.state), false);
  assertNoStage(f);
  assertSuccess(f.run());
  assert.equal(readFileSync(f.target, "utf8"), newBinary + "# signed\n");
  assertNoStage(f);
});

test("Darwin: codesign prefers the exact certificate of the already-installed binary", unixOnly, t => {
  const corpHash = "CD4DC5FB63D2660DD8DE5C588EC0D9C874A6709F";
  const personalDevHash = "921E2C44764830F26D193BC4C8E0DE2248352D48";
  const f = fixture(t, { os: "Darwin", stubs: { security: securityStub } });
  const signLog = path.join(f.repo, "codesign.log");
  const result = f.run({
    CODESIGN_IDENTITY: "",
    TEST_CODESIGN_LOG: signLog,
    TEST_INSTALLED_CODESIGN_INFO: [
      "Authority=Apple Development: Wu Tian (M5CQWLPS2Y)",
      "Authority=Apple Worldwide Developer Relations Certification Authority",
      "TeamIdentifier=DMJXDB9H6Q",
    ].join("\n"),
    TEST_FIND_IDENTITY_OUT: [
      `  1) 866664F39DD85E77B5BD737DC4600264994B82F0 "Apple Development: Revoked User (NL5J3R5MGL)" (CSSMERR_TP_CERT_REVOKED)`,
      `  2) ${corpHash} "Developer ID Application: Sina.Com Technology (China) Co., Ltd. (MPXZ3AAD6Q)"`,
      `  3) ${personalDevHash} "Apple Development: Wu Tian (M5CQWLPS2Y)"`,
    ].join("\n"),
  });
  assertSuccess(result);
  assert.equal(readFileSync(signLog, "utf8").trim(), personalDevHash);
});

test("Darwin: codesign falls back to same TeamIdentifier as installed binary instead of unrelated Developer ID", unixOnly, t => {
  const corpHash = "CD4DC5FB63D2660DD8DE5C588EC0D9C874A6709F";
  const colleagueHash = "74039B71CF2D63CDC97CD7D01ED8B60CC353334E";
  const personalDevHash = "921E2C44764830F26D193BC4C8E0DE2248352D48";
  const f = fixture(t, { os: "Darwin", stubs: { security: securityStub } });
  const signLog = path.join(f.repo, "codesign.log");
  const result = f.run({
    CODESIGN_IDENTITY: "",
    TEST_CODESIGN_LOG: signLog,
    // Installed binary is an official Developer ID release whose private key is not present locally.
    TEST_INSTALLED_CODESIGN_INFO: [
      "Authority=Developer ID Application: Wu Tian (DMJXDB9H6Q)",
      "TeamIdentifier=DMJXDB9H6Q",
    ].join("\n"),
    TEST_FIND_IDENTITY_OUT: [
      `  1) 866664F39DD85E77B5BD737DC4600264994B82F0 "Apple Development: Revoked User (NL5J3R5MGL)" (CSSMERR_TP_CERT_REVOKED)`,
      `  2) ${colleagueHash} "Apple Development: Wei Cheng (P9KMJ2UFM6)"`,
      `  3) ${corpHash} "Developer ID Application: Sina.Com Technology (China) Co., Ltd. (MPXZ3AAD6Q)"`,
      `  4) ${personalDevHash} "Apple Development: Wu Tian (M5CQWLPS2Y)"`,
    ].join("\n"),
    TEST_FIND_CERTIFICATE_OUT: [
      `SHA-1 hash: ${colleagueHash}`,
      "OU=MPXZ3AAD6Q",
      `SHA-1 hash: ${corpHash}`,
      "OU=MPXZ3AAD6Q",
      `SHA-1 hash: ${personalDevHash}`,
      "OU=DMJXDB9H6Q",
    ].join("\n"),
    TEST_INSTALLED_DR: 'identifier "com.naituw.humaninloop" and certificate leaf[subject.OU] = DMJXDB9H6Q',
    TEST_STAGED_DR: 'identifier "com.naituw.humaninloop" and certificate leaf[subject.CN] = "Apple Development: Wu Tian (M5CQWLPS2Y)"',
  });
  assertSuccess(result);
  assert.equal(readFileSync(signLog, "utf8").trim(), personalDevHash);
  assert.match(result.stderr, /Designated Requirement 已变更/);
});

test("Darwin: fresh install ignores revoked identities and prefers AskHuman team before foreign Developer ID", unixOnly, t => {
  const corpHash = "CD4DC5FB63D2660DD8DE5C588EC0D9C874A6709F";
  const personalDevHash = "921E2C44764830F26D193BC4C8E0DE2248352D48";
  const f = fixture(t, { os: "Darwin", fresh: true, stubs: { security: securityStub } });
  const signLog = path.join(f.repo, "codesign.log");
  const result = f.run({
    CODESIGN_IDENTITY: "",
    TEST_CODESIGN_LOG: signLog,
    TEST_FIND_IDENTITY_OUT: [
      `  1) 866664F39DD85E77B5BD737DC4600264994B82F0 "Developer ID Application: Revoked (DMJXDB9H6Q)" (CSSMERR_TP_CERT_REVOKED)`,
      `  2) ${corpHash} "Developer ID Application: Sina.Com Technology (China) Co., Ltd. (MPXZ3AAD6Q)"`,
      `  3) ${personalDevHash} "Apple Development: Wu Tian (M5CQWLPS2Y)"`,
    ].join("\n"),
    TEST_FIND_CERTIFICATE_OUT: [
      `SHA-1 hash: ${corpHash}`,
      "OU=MPXZ3AAD6Q",
      `SHA-1 hash: ${personalDevHash}`,
      "OU=DMJXDB9H6Q",
    ].join("\n"),
  });
  assertSuccess(result);
  assert.equal(readFileSync(signLog, "utf8").trim(), personalDevHash);

  // When only revoked identities exist, fall back cleanly to ad-hoc ("-").
  const adhoc = fixture(t, { os: "Darwin", fresh: true, stubs: { security: securityStub } });
  const adhocLog = path.join(adhoc.repo, "codesign.log");
  assertSuccess(adhoc.run({
    CODESIGN_IDENTITY: "",
    TEST_CODESIGN_LOG: adhocLog,
    TEST_FIND_IDENTITY_OUT:
      '  1) 866664F39DD85E77B5BD737DC4600264994B82F0 "Apple Development: Revoked (NL5J3R5MGL)" (CSSMERR_TP_CERT_REVOKED)',
  }));
  assert.equal(readFileSync(adhocLog, "utf8").trim(), "-");
});
