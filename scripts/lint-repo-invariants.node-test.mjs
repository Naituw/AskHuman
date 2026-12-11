import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import {
  checkIosWebKitOverlay,
  checkObjc2DefaultFeatures,
  checkRetiredEnvNames,
  parseAhPreviewRuntimeDeps,
  parseReleasePackageOpt3,
  parseRetiredEnvNames,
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

test("checkRetiredEnvNames takes the names from the refusal and flags every other mention", () => {
  const root = mkdtempSync(path.join(os.tmpdir(), "ah-retired-env-"));
  try {
    const write = (relative, text) => {
      const full = path.join(root, relative);
      mkdirSync(path.dirname(full), { recursive: true });
      writeFileSync(full, text);
    };
    const source = 'const RETIRED: [&str; 2] = ["ASKHUMAN_OLD_HOME", "ASKHUMAN_OLD_KEYCHAIN"];\n';
    assert.deepEqual(parseRetiredEnvNames(source), ["ASKHUMAN_OLD_HOME", "ASKHUMAN_OLD_KEYCHAIN"]);
    assert.deepEqual(parseRetiredEnvNames("const OTHER: u8 = 1;"), []);

    write("src-tauri/src/development/retired_env.rs", source);
    // The refusal and the scripts that prove it may spell the names.
    write("scripts/system-home-routing-smoke.mjs", "env.ASKHUMAN_OLD_HOME = poison;\n");
    write("scripts/real-agent-routing-e2e.mjs", "const names = ['ASKHUMAN_OLD_KEYCHAIN'];\n");
    // Everything else may not, whatever the file kind, and a longer name is a different variable.
    write("src-tauri/src/other.rs", "fn a() {}\nlet home = std::env::var(\"ASKHUMAN_OLD_HOME\");\n");
    write("docs/guide.md", "Set `ASKHUMAN_OLD_KEYCHAIN=1` to skip the keychain.\n");
    write("scripts/clean.mjs", "const kept = 'ASKHUMAN_OLD_HOME_DIR and ASKHUMAN_OLD_HOMES';\n");
    writeFileSync(path.join(root, "image.bin"), Buffer.from([0, 1, 2, 65, 83, 75, 72, 85, 77, 65, 78]));
    const files = [
      "src-tauri/src/development/retired_env.rs",
      "scripts/system-home-routing-smoke.mjs",
      "scripts/real-agent-routing-e2e.mjs",
      "src-tauri/src/other.rs",
      "docs/guide.md",
      "scripts/clean.mjs",
      "image.bin",
      "deleted-but-still-listed.txt",
    ];
    const errors = checkRetiredEnvNames(root, files);
    assert.equal(errors.length, 2, errors.join("\n"));
    assert.ok(errors.some((e) => e.startsWith("src-tauri/src/other.rs:2 ") && e.includes("ASKHUMAN_OLD_HOME")));
    assert.ok(errors.some((e) => e.startsWith("docs/guide.md:1 ") && e.includes("ASKHUMAN_OLD_KEYCHAIN")));

    rmSync(path.join(root, "src-tauri/src/development/retired_env.rs"));
    const lost = checkRetiredEnvNames(root, files);
    assert.equal(lost.length, 1);
    assert.match(lost[0], /cannot read the retired variable names/);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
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
