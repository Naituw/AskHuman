import assert from "node:assert/strict";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import {
  checkPublicHygiene,
  loadDenylist,
  parseDenylist,
  scanLine,
  scanText,
  scanUnifiedDiff,
} from "./lint-public-hygiene.mjs";

test("local-user-path flags non-placeholder OS usernames (case-insensitive Windows, forward slashes, numeric) and allows placeholders", () => {
  const macBad = scanLine("src/a.ts", 1, `const p = "${"/Users/" + "jdoe/repo"}";`);
  assert.equal(macBad.length, 1);
  assert.equal(macBad[0].rule, "local-user-path");

  const numericBad = scanLine("src/a.ts", 1, `const p = "${"/Users/" + "10042/repo"}";`);
  assert.equal(numericBad.length, 1);
  assert.equal(numericBad[0].rule, "local-user-path");

  const linBad = scanLine("docs/a.md", 2, `path: ${"/home/" + "jdoe/app"}`);
  assert.equal(linBad.length, 1);
  assert.equal(linBad[0].rule, "local-user-path");

  for (const sample of [
    "C:\\USERS\\" + "jdoe\\work",
    "D:/users/" + "jdoe/repo",
  ]) {
    const winBad = scanLine("src/a.rs", 3, `let p = "${sample}";`);
    assert.equal(winBad.length, 1, `expected match for ${sample}`);
    assert.equal(winBad[0].rule, "local-user-path");
  }

  const allowed = [
    'const a = "/Users/me/Developer/AskHuman";',
    'const b = "/Users/mellow/app";',
    'const c = "/home/u/.codex/hooks.json";',
    'const d = "${tmp}/home/agents.json";',
    'const g = "file://host/home/test.txt";',
    'const e = "C:\\Users\\me\\AppData";',
    "const f = `/Users/${user}/repo`;",
  ];
  for (const line of allowed) {
    assert.deepEqual(scanLine("src/ok.ts", 1, line), [], `unexpected finding for: ${line}`);
  }
});

test("real-email flags consumer/corporate domains (including mailto: and URL query params) and stays linear on huge input", () => {
  const bad = scanLine("docs/note.md", 5, `Account: ${"alice.smith" + "@gmail.com"}`);
  assert.equal(bad.length, 1);
  assert.equal(bad[0].rule, "real-email");

  const badMailto = scanLine("docs/note.md", 6, `Contact: mailto:${"alice.smith" + "@gmail.com"}`);
  assert.equal(badMailto.length, 1);
  assert.equal(badMailto[0].rule, "real-email");

  const badQuery = scanLine(
    "docs/note.md",
    7,
    `https://example.org/profile?email=${"alice.smith" + "@gmail.com"}`
  );
  assert.equal(badQuery.length, 1);
  assert.equal(badQuery[0].rule, "real-email");

  const allowed = [
    "dev@example.invalid",
    "owner@example.com",
    "128x128@2x.png",
    "https://user:pass@registry.npmjs.org/pkg",
    "HTTP://token:x-oauth@github.com/org/repo",
    "git@github.com:owner/repo.git",
    "ssh://user@github.com/owner/repo",
  ];
  for (const line of allowed) {
    assert.deepEqual(scanLine("docs/ok.md", 1, line), [], `unexpected finding for: ${line}`);
  }

  // Linear-time guard against ReDoS both in EMAIL_RE and in isSafeEmail prefix inspection.
  const started = Date.now();
  scanLine("docs/huge1.md", 1, "a@" + "x-".repeat(32768) + "end");
  const withEmail = scanLine("docs/huge2.md", 1, "x-".repeat(32768) + " " + "alice" + "@gmail.com");
  assert.equal(withEmail.length, 1);
  assert.ok(Date.now() - started < 200, "email scanning must remain linear on 64 KiB hyphenated lines");
});

test("apple-udid flags hardware UDIDs and allows synthetic zero placeholders", () => {
  const bad = scanLine("docs/a.md", 1, `device ${"00008111-" + "1234ABCD5678EF01"}`);
  assert.equal(bad.length, 1);
  assert.equal(bad[0].rule, "apple-udid");

  assert.deepEqual(scanLine("docs/a.md", 1, "device 00000000-0000000000000001"), []);
});

test("apple-signing-identity flags non-placeholder certificate CNs (including apostrophes) and allows synthetic ones", () => {
  const bad = scanLine(
    "scripts/sign.py",
    1,
    `IDENTITY = "${"Developer ID Application: " + "Jane O'Connor (A1B2C3D4E5)"}"`
  );
  assert.equal(bad.length, 1);
  assert.equal(bad[0].rule, "apple-signing-identity");

  const allowed = [
    "Authority=Developer ID Application: Maintainer (DMJXDB9H6Q)",
    "Authority=Developer ID Application: Example Corp Technology Inc. (CORP000001)",
    "Authority=Apple Development: Alex Chen (DEV0000002)",
    "Authority=Apple Development: Revoked User (REV0000001)",
    "Authority=Apple Development: Custom Placeholder (DEV0000009)",
  ];
  for (const line of allowed) {
    assert.deepEqual(scanLine("scripts/test.mjs", 1, line), [], `unexpected finding for: ${line}`);
  }
});

test("private-lan-ip flags valid LAN IPs in docs/JSON and non-trivial 192.168 subnets in code", () => {
  const docBad = scanLine("docs/spec.md", 1, `SSH to ${"192.168." + "99.42"}`);
  assert.equal(docBad.length, 1);
  assert.equal(docBad[0].rule, "private-lan-ip");

  const jsonBad = scanLine("config/local.json", 1, `{"host": "${"10.20." + "30.40"}"}`);
  assert.equal(jsonBad.length, 1);
  assert.equal(jsonBad[0].rule, "private-lan-ip");

  const codeNonTrivial = scanLine("src/net.rs", 1, `let host = "${"192.168." + "42.7"}";`);
  assert.equal(codeNonTrivial.length, 1);
  assert.equal(codeNonTrivial[0].rule, "private-lan-ip");

  assert.deepEqual(scanLine("docs/spec.md", 1, "invalid ip 192.168.999.1"), []);
  assert.deepEqual(scanLine("docs/spec.md", 1, "SSH to 192.0.2.10"), []);
  assert.deepEqual(scanLine("src/ios/transport.rs", 1, 'assert!(!is_loopback_host("192.168.1.2"));'), []);
  assert.deepEqual(scanLine("relay/test/scf.test.js", 1, 'const hop = "10.1.1.1";'), []);
});

test("secret-material catches PEM headers and provider token prefixes", () => {
  const pem = scanLine("src/a.txt", 1, "-----BEGIN " + "PRIVATE KEY-----");
  assert.equal(pem.length, 1);
  assert.equal(pem[0].rule, "secret-material");

  const ghp = scanLine("src/a.txt", 2, "token=" + "ghp_" + "a1b2c3d4e5f6g7h8i9j0k1l2");
  assert.equal(ghp.length, 1);
  assert.equal(ghp[0].rule, "secret-material");

  const aws = scanLine("src/a.txt", 3, "key=" + "AKIA" + "0123456789ABCDEF");
  assert.equal(aws.length, 1);
  assert.equal(aws[0].rule, "secret-material");
});

test("profanity catches explicit terms without false positives on normal identifiers or Chinese kinship prose", () => {
  const badEn = scanLine("docs/a.md", 1, "user replied " + "w" + "tf");
  assert.equal(badEn.length, 1);
  assert.equal(badEn[0].rule, "profanity");

  const badZh = scanLine("docs/a.md", 2, "otherwise " + "\u800d\u6d41\u6c13");
  assert.equal(badZh.length, 1);
  assert.equal(badZh[0].rule, "profanity");

  const clean = [
    "const hit = element.isHittable && aliasHits > 0;",
    "User asked to run the prototype: \u7ed9\u6211\u64cd\u4f5c\u770b\u6548\u679c",
    "Device names: \u5988\u5988\u7684\u624b\u673a / \u6211\u5988\u7684\u624b\u673a / \u7238\u5988\u7684\u624b\u673a",
    "const className = 'pass';",
  ];
  for (const line of clean) {
    assert.deepEqual(scanLine("src/ok.ts", 1, line), [], `unexpected finding for: ${line}`);
  }
});

test("hygiene-ok marker exempts intentional fixture lines", () => {
  const line = `const sample = "${"/Users/" + "jdoe/demo"}"; // hygiene-ok: parser edge case`;
  assert.deepEqual(scanLine("src/test.ts", 1, line), []);
});

test("scanUnifiedDiff checks only newly added lines and strips trailing tab from paths with spaces", () => {
  const diff = [
    "diff --git a/docs/my notes.md b/docs/my notes.md",
    "--- a/docs/my notes.md\t",
    "+++ b/docs/my notes.md\t",
    "@@ -1,2 +1,2 @@",
    `-${"/Users/" + "oldrealuser/repo"}`,
    "+/Users/me/repo",
    "@@ -10,1 +10,1 @@",
    `+SSH ${"10.20." + "30.40"}`,
  ].join("\n");
  const findings = scanUnifiedDiff(diff);
  assert.equal(findings.length, 1);
  assert.equal(findings[0].file, "docs/my notes.md");
  assert.equal(findings[0].rule, "private-lan-ip");
  assert.equal(findings[0].line, 10);
});

test("private denylist supports literal, exact, word, regex, safe invalid-regex error, and full-line redaction", () => {
  const missing = loadDenylist(path.join(os.tmpdir(), `nonexistent-denylist-${Date.now()}.txt`));
  assert.deepEqual(missing, []);

  assert.throws(
    () => parseDenylist("regex:[unclosed-secret-term"),
    (err) => err.message.includes("entry #1") && !err.message.includes("unclosed-secret-term")
  );

  const tmpDir = mkdtempSync(path.join(os.tmpdir(), "ah-hygiene-deny-"));
  try {
    const denyPath = path.join(tmpDir, "denylist.txt");
    const secretProject = "Acme" + "InternalRepo";
    const exactToken = "CaseSensitive" + "Codename";
    const wordToken = "corp" + "cli";
    const secretUser = "priv" + "user";
    writeFileSync(
      denyPath,
      [
        "# Local private terms",
        secretProject,
        `exact:${exactToken}`,
        `word:${wordToken}`,
        "regex:internal-host-[0-9]+",
        `regex:/Users/${secretUser}/`,
      ].join("\n")
    );
    const rules = loadDenylist(denyPath);
    assert.equal(rules.length, 5);

    const f1 = scanText("docs/a.md", `cloned ${secretProject.toLowerCase()} today`, rules);
    assert.equal(f1.length, 1);
    assert.equal(f1[0].rule, "private-denylist");
    assert.ok(!f1[0].message.toLowerCase().includes(secretProject.toLowerCase()), "must never echo private term");
    assert.match(f1[0].message, /#2\b/);

    // Even a contextual regex match redacts Layer 1 diagnostics on the same line.
    const both = scanLine("src/a.ts", 1, `const p = "${"/Users/" + secretUser + "/repo"}";`, rules);
    assert.equal(both.length, 2);
    for (const f of both) {
      assert.ok(!f.message.toLowerCase().includes(secretUser), `private term echoed in ${f.rule}: ${f.message}`);
    }

    assert.equal(scanLine("docs/a.md", 1, exactToken.toLowerCase(), rules).length, 0);
    assert.equal(scanLine("docs/a.md", 1, exactToken, rules).length, 1);

    assert.equal(scanLine("docs/a.md", 1, `my${wordToken}tool`, rules).length, 0);
    assert.equal(scanLine("docs/a.md", 1, `run ${wordToken} now`, rules).length, 1);

    assert.equal(scanLine("docs/a.md", 1, "ssh internal-host-42", rules).length, 1);
  } finally {
    rmSync(tmpDir, { recursive: true, force: true });
  }
});

test("live workspace passes public hygiene structural checks", () => {
  const errors = checkPublicHygiene(undefined, { denylist: parseDenylist("") });
  assert.deepEqual(errors, []);
});
