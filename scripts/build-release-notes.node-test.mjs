import assert from "node:assert/strict";
import test from "node:test";
import {
  buildReleaseNotes,
  compareStableVersions,
  parseStableVersion,
  SCHEMA_VERSION,
  STABLE_TAG_PATTERN,
} from "./build-release-notes.mjs";

test("parseStableVersion accepts canonical X.Y.Z tags and rejects prereleases", () => {
  assert.equal(parseStableVersion("v0.21.1"), "0.21.1");
  assert.equal(parseStableVersion("1.2.3"), "1.2.3");
  assert.equal(parseStableVersion("v0.21.2-rc.1"), null);
  assert.equal(parseStableVersion("v0.21"), null);
  assert.equal(parseStableVersion("v01.0.0"), null);
  assert.ok(compareStableVersions("0.21.2", "0.21.10") < 0);
});

test("buildReleaseNotes prefers overrides, skips prerelease tags in ranges, and resolves oldest tag SHA", () => {
  const cliffCalls = [];
  const overrides = new Map([["0.21.1", "\n### Features\n- Hand-written 0.21.1\n"]]);
  const tags = ["v0.1.0", "v0.21.0", "v0.21.1", "v0.21.2-rc.1", "v0.21.2"];
  const sha010 = "a".repeat(40);

  const result = buildReleaseNotes({
    version: "0.21.2",
    repoRoot: "/repo",
    runGit: (args) => {
      if (args[0] === "tag") return `${tags.join("\n")}\n`;
      if (args[0] === "rev-parse" && args[2] === "v0.1.0^{commit}") return `${sha010}\n`;
      throw new Error(`unexpected git call: ${args.join(" ")}`);
    },
    runGitCliff: (args) => {
      cliffCalls.push(args);
      const last = args[args.length - 1];
      if (last === "v0.21.1..v0.21.2") return "\n\n### Fixes\n- RC-to-stable body\n";
      if (last === "v0.1.0..v0.21.0") return "### Features\n- 0.21.0 body\n";
      if (last === sha010) return "### Features\n- Initial 0.1.0\n";
      throw new Error(`unexpected git-cliff args: ${args.join(" ")}`);
    },
    readOverride: (ver) => overrides.get(ver) ?? null,
  });

  assert.equal(result.changelog, "### Fixes\n- RC-to-stable body\n");
  assert.equal(result.index.schemaVersion, SCHEMA_VERSION);
  assert.deepEqual(
    result.index.entries.map((e) => e.version),
    ["0.21.2", "0.21.1", "0.21.0", "0.1.0"]
  );
  assert.equal(result.index.entries[1].body, "### Features\n- Hand-written 0.21.1");
  // Every git-cliff invocation must pass the stable tag pattern and never split on v0.21.2-rc.1.
  assert.ok(cliffCalls.every((args) => args.includes("--tag-pattern") && args.includes(STABLE_TAG_PATTERN)));
  assert.ok(cliffCalls.some((args) => args[args.length - 1] === "v0.21.1..v0.21.2"));
  assert.ok(cliffCalls.some((args) => args[args.length - 1] === sha010));
});

test("buildReleaseNotes supports untagged verification builds and older-tag retries without leaking future releases", () => {
  const cliffCalls = [];
  const tags = ["v0.20.0", "v0.21.0", "v0.21.1", "v0.21.2"];

  // Untagged verification build for candidate 0.21.3 at HEAD.
  const verify = buildReleaseNotes({
    version: "0.21.3",
    targetRef: "HEAD",
    repoRoot: "/repo",
    runGit: (args) => (args[0] === "tag" ? `${tags.join("\n")}\n` : ""),
    runGitCliff: (args) => {
      cliffCalls.push(args);
      return "### Fixes\n- Candidate notes\n";
    },
    readOverride: (ver) => (ver === "0.21.3" ? null : `Notes for ${ver}`),
  });
  assert.equal(verify.index.entries[0].version, "0.21.3");
  assert.deepEqual(cliffCalls[0], [
    "--config",
    "cliff.toml",
    "--tag-pattern",
    STABLE_TAG_PATTERN,
    "--tag",
    "v0.21.3",
    "v0.21.2..HEAD",
  ]);

  // Retrying v0.21.1 after v0.21.2 already exists excludes v0.21.2 from v0.21.1's index.
  const retry = buildReleaseNotes({
    version: "0.21.1",
    repoRoot: "/repo",
    runGit: (args) => (args[0] === "tag" ? `${tags.join("\n")}\n` : ""),
    runGitCliff: () => {
      throw new Error("should not call git-cliff when overrides exist");
    },
    readOverride: (ver) => `Notes for ${ver}`,
  });
  assert.deepEqual(
    retry.index.entries.map((e) => e.version),
    ["0.21.1", "0.21.0", "0.20.0"]
  );
});

test("buildReleaseNotes computes predecessors before maxEntries truncation and enforces non-empty current body", () => {
  const ranges = [];
  const tags = ["v0.1.0", "v0.2.0", "v0.3.0", "v0.4.0"];

  const truncated = buildReleaseNotes({
    version: "0.4.0",
    maxEntries: 2,
    repoRoot: "/repo",
    runGit: (args) => (args[0] === "tag" ? `${tags.join("\n")}\n` : ""),
    runGitCliff: (args) => {
      ranges.push(args[args.length - 1]);
      return `Body for ${args[args.length - 1]}`;
    },
    readOverride: () => null,
  });

  // Retained entries are [0.4.0, 0.3.0], and 0.3.0 must STILL use v0.2.0..v0.3.0 (not oldest-SHA).
  assert.deepEqual(
    truncated.index.entries.map((e) => e.version),
    ["0.4.0", "0.3.0"]
  );
  assert.deepEqual(ranges, ["v0.3.0..v0.4.0", "v0.2.0..v0.3.0"]);

  // Empty current stable body throws; empty historical bodies are omitted.
  assert.throws(
    () =>
      buildReleaseNotes({
        version: "0.4.0",
        repoRoot: "/repo",
        runGit: (args) => (args[0] === "tag" ? `${tags.join("\n")}\n` : ""),
        runGitCliff: () => "   \n\n",
        readOverride: () => null,
      }),
    /empty/i
  );

  const sparse = buildReleaseNotes({
    version: "0.4.0",
    repoRoot: "/repo",
    runGit: (args) => {
      if (args[0] === "tag") return `${tags.join("\n")}\n`;
      if (args[0] === "rev-parse") return `${"b".repeat(40)}\n`;
      return "";
    },
    runGitCliff: (args) => (args[args.length - 1] === "v0.3.0..v0.4.0" ? "Current body" : "   "),
    readOverride: () => null,
  });
  assert.deepEqual(
    sparse.index.entries.map((e) => e.version),
    ["0.4.0"]
  );
});
