#!/usr/bin/env node
// Keep the Android session mark vocabulary in sync with the daemon and the desktop.
import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { VOCAB_JSON } from "./gen-session-mark-vocab-swift.mjs";

const ROOT = fileURLToPath(new URL("../", import.meta.url));
const PACKAGE = "com.naituw.humaninloop.engine";
export const VOCAB_KOTLIN = `android/core-engine/src/main/kotlin/${PACKAGE.replaceAll(".", "/")}/SessionMarkVocab.generated.kt`;

export function renderVocabKotlin(vocab) {
  const quote = value => JSON.stringify(value).replaceAll("$", "\\$");
  const colors = vocab.colors.map(color => {
    const hex = vocab.colorHex[color];
    if (!/^#[0-9A-Fa-f]{6}$/.test(hex)) throw new Error(`Invalid colorHex.${color}`);
    return `        ${quote(color)} to 0x${hex.slice(1).toUpperCase()},`;
  });
  const ranges = name => `    val ${name} = listOf(
${vocab[name].map(([low, high]) => `        ${low}..${high},`).join("\n")}
    )`;
  return `// Generated from ${VOCAB_JSON} by scripts/gen-session-mark-vocab-kotlin.mjs. Do not edit.
package ${PACKAGE}

object SessionMarkVocab {
    val colors = listOf(${vocab.colors.map(quote).join(", ")})
    val colorHex = mapOf(
${colors.join("\n")}
    )
    val icons = listOf(
${vocab.icons.map(name => `        ${quote(name)},`).join("\n")}
    )
    const val maxLabelChars = ${vocab.maxLabelChars}
    const val maxEntries = ${vocab.maxEntries}

    // Inclusive Unicode scalar ranges, including supplementary planes.
${ranges("emojiRanges")}
${ranges("blockedRanges")}
${ranges("separatorRanges")}
}
`;
}

export function checkVocabKotlin(root = ROOT) {
  const target = path.join(root, VOCAB_KOTLIN);
  const text = renderVocabKotlin(JSON.parse(readFileSync(path.join(root, VOCAB_JSON), "utf8")));
  return existsSync(target) && readFileSync(target, "utf8") === text
    ? []
    : [`${VOCAB_KOTLIN} is stale. Run node scripts/gen-session-mark-vocab-kotlin.mjs`];
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  if (process.argv.includes("--check")) {
    const errors = checkVocabKotlin();
    for (const error of errors) console.error(error);
    if (errors.length) process.exitCode = 1;
  } else {
    const target = path.join(ROOT, VOCAB_KOTLIN);
    mkdirSync(path.dirname(target), { recursive: true });
    writeFileSync(target, renderVocabKotlin(JSON.parse(readFileSync(path.join(ROOT, VOCAB_JSON), "utf8"))));
  }
}
