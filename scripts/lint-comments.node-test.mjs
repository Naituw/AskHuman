import assert from "node:assert/strict";
import test from "node:test";
import { extractLineComment, findNonEnglishAddedComments } from "./lint-comments.mjs";

test("extractLineComment ignores string literals and Rust lifetimes", () => {
  assert.equal(
    extractLineComment('let msg = "中文 // 不是注释";', "src-tauri/src/cli/mod.rs"),
    null
  );
  assert.equal(
    extractLineComment("fn foo<'a>(s: &'a str) -> &'a str { s } // ok", "src-tauri/src/cli/mod.rs"),
    "// ok"
  );
  assert.equal(
    extractLineComment("let x = 1; // 中文注释", "src-tauri/src/cli/mod.rs"),
    "// 中文注释"
  );
  assert.equal(
    extractLineComment("#!/usr/bin/env bash", "scripts/test.sh"),
    null
  );
  assert.equal(
    extractLineComment("echo '中文' # 中文注释", "scripts/test.sh"),
    "# 中文注释"
  );
});

test("findNonEnglishAddedComments catches newly added CJK comments and ignores removed/context lines", () => {
  const diff = [
    "diff --git a/src-tauri/src/foo.rs b/src-tauri/src/foo.rs",
    "--- a/src-tauri/src/foo.rs",
    "+++ b/src-tauri/src/foo.rs",
    "@@ -1,3 +1,5 @@",
    " // 已有的旧中文上下文",
    "-// 被删掉的中文注释",
    "+// English comment is fine",
    '+let label = "中文字符串常量";',
    "+// 新增的中文注释",
  ].join("\n");

  const findings = findNonEnglishAddedComments(diff);
  assert.equal(findings.length, 1);
  assert.equal(findings[0].file, "src-tauri/src/foo.rs");
  assert.equal(findings[0].line, 4);
  assert.equal(findings[0].comment, "// 新增的中文注释");
});
