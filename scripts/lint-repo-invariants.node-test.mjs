import assert from "node:assert/strict";
import test from "node:test";
import {
  checkObjc2DefaultFeatures,
  parseAhPreviewRuntimeDeps,
  parseReleasePackageOpt3,
  runAllChecks,
} from "./lint-repo-invariants.mjs";

test("repository invariants hold on the live workspace", () => {
  const failures = runAllChecks(undefined, { includeCargoTree: true });
  assert.deepEqual(failures, []);
});

test("checkObjc2DefaultFeatures rejects objc2 framework deps with default features enabled", () => {
  const badToml = `
objc2 = "0.6"
objc2-app-kit = { version = "0.3", features = ["NSWindow"] }
objc2-foundation = { version = "0.3", default-features = false, features = ["NSString"] }
`;
  const errs = checkObjc2DefaultFeatures(badToml);
  assert.equal(errs.length, 1);
  assert.match(errs[0], /objc2-app-kit/);
});

test("parseAhPreviewRuntimeDeps excludes proc-macro subtrees and matches opt-level=3 entries", () => {
  const sampleTree = `
0ah-preview v0.1.0
1ravif v0.11.20
2rav1e v0.7.1
3noop_proc_macro v0.3.0 (proc-macro)
4proc-macro2 v1.0.95
5unicode-ident v1.0.18
3new_debug_unreachable v1.0.6
`;
  const deps = parseAhPreviewRuntimeDeps(sampleTree);
  assert.deepEqual([...deps].sort(), [
    "ah-preview",
    "new_debug_unreachable",
    "rav1e",
    "ravif",
  ]);
  const opt3 = parseReleasePackageOpt3(`
[profile.release.package]
ah-preview = { opt-level = 3 }
rav1e = { opt-level = 3 }
[profile.dev]
debug = 1
`);
  assert.deepEqual([...opt3].sort(), ["ah-preview", "rav1e"]);
});
