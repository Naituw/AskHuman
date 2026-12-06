import assert from "node:assert/strict";
import test from "node:test";
import { validateCommitMessage } from "./lint-commit-msg.mjs";

test("accepts valid Conventional Commits headers", () => {
  for (const msg of [
    "feat(update): add in-app self-update via daemon drain",
    "fix(popup,cli): prevent blank frame on resize",
    "chore!: drop legacy window mode",
    "docs(ios): switch TestFlight release notes to concise style [skip ci]",
    "fix(ios): keep iOS 26 toolbar visible",
    "feat(ipc): keep PROTOCOL_VERSION compatible\n\nRelease-Note: skip",
    "Merge pull request #42 from owner/branch",
    'Revert "feat(cli): add flag"',
  ]) {
    const res = validateCommitMessage(msg);
    assert.equal(res.ok, true, `${msg} -> ${res.errors.join("; ")}`);
  }
});

test("rejects malformed, CJK, capitalized, period-terminated, or overly long subjects", () => {
  const bad = [
    "update stuff",
    "unknown(cli): add thing",
    "feat(cli): Add uppercase start",
    "feat(cli): trailing period.",
    "fix(cli): 修复中文提交信息",
    "feat(cli): " + "a".repeat(73),
    "feat(cli): valid subject\n\nRelease-Note:   ",
  ];
  for (const msg of bad) {
    const res = validateCommitMessage(msg);
    assert.equal(res.ok, false, `expected failure for: ${msg}`);
  }
});

test("ignores git comment lines and scissor diffs", () => {
  const raw = [
    "refactor(daemon): simplify slot locking",
    "# Please enter the commit message",
    "# ------------------------ >8 ------------------------",
    "+ // 中文 diff line that must be ignored",
  ].join("\n");
  assert.equal(validateCommitMessage(raw).ok, true);
});
