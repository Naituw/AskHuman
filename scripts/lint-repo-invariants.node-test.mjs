import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import {
  checkIosWebKitOverlay,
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

test("checkIosWebKitOverlay flags the WebKit calls that link libswiftWebKit and spares the Objective-C forms", () => {
  const root = mkdtempSync(path.join(os.tmpdir(), "ah-webkit-overlay-"));
  try {
    const views = path.join(root, "ios/AskHuman/Views");
    mkdirSync(views, { recursive: true });
    mkdirSync(path.join(root, "ios/Packages/Kit/Sources/Kit"), { recursive: true });
    writeFileSync(
      path.join(views, "Bad.swift"),
      [
        "func a() async throws {",
        "    _ = try await webView.evaluateJavaScript(script, contentWorld: world)",
        "    webView.evaluateJavaScript(script, in: nil, in: world) { result in",
        "        print(result)",
        "    }",
        "    webView.callAsyncJavaScript(body, arguments: [:], in: nil, in: world)",
        "}",
      ].join("\n")
    );
    writeFileSync(
      path.join(views, "Good.swift"),
      [
        "// evaluateJavaScript(script, contentWorld: world) and callAsyncJavaScript are named in a comment only.",
        "func b() async throws {",
        "    _ = try await webView.evaluateJavaScript(script)",
        "    webView.evaluateJavaScript(script, completionHandler: nil)",
        "    webView.__evaluateJavaScript(script, inFrame: nil, in: world) { value, error in",
        "        print(value as Any, error as Any)",
        "    }",
        "}",
      ].join("\n")
    );
    writeFileSync(
      path.join(root, "ios/Packages/Kit/Sources/Kit/Kit.swift"),
      "func c(_ config: WKPDFConfiguration) {}\n"
    );
    const errors = checkIosWebKitOverlay(root);
    assert.equal(errors.length, 4, errors.join("\n"));
    assert.ok(errors.some((e) => e.includes("Bad.swift:2") && e.includes("contentWorld")));
    assert.ok(errors.some((e) => e.includes("Bad.swift:3") && e.includes("Result handler")));
    assert.ok(errors.some((e) => e.includes("Bad.swift:6") && e.includes("callAsyncJavaScript")));
    assert.ok(errors.some((e) => e.includes("Kit.swift:1") && e.includes("WKPDFConfiguration")));
    assert.ok(!errors.some((e) => e.includes("Good.swift")));
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});
