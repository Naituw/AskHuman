import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, unlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { crc32, deflateSync } from "node:zlib";

const comparator = fileURLToPath(new URL("../ios-baseline-compare.mjs", import.meta.url));
const singleton = fileURLToPath(new URL("../ios-singleton-baseline.mjs", import.meta.url));

function chunk(type, bytes) {
  const result = Buffer.alloc(bytes.length + 12);
  result.writeUInt32BE(bytes.length);
  result.write(type, 4);
  bytes.copy(result, 8);
  result.writeUInt32BE(crc32(result.subarray(4, -4)), result.length - 4);
  return result;
}

function png(rows, compressionLevel = 6) {
  const header = Buffer.from([0, 0, 0, 0, 0, 0, 0, 0, 8, 6, 0, 0, 0]);
  header.writeUInt32BE(rows[0].length / 4);
  header.writeUInt32BE(rows.length, 4);
  const scanlines = Buffer.from(rows.flatMap(row => [0, ...row]));
  return Buffer.concat([
    Buffer.from("89504e470d0a1a0a", "hex"), chunk("IHDR", header),
    chunk("IDAT", deflateSync(scanlines, { level: compressionLevel })), chunk("IEND", Buffer.alloc(0)),
  ]);
}

const unchanged = [20, 40, 60, 255];
const rows = [[...unchanged, ...unchanged], [...unchanged, ...unchanged]];

function compare(t, before, after) {
  const folder = mkdtempSync(join(tmpdir(), "ah-ios-baseline-test-"));
  t.after(() => rmSync(folder, { recursive: true, force: true }));
  const baseline = join(folder, "before.png");
  const candidate = join(folder, "after.png");
  const heatmap = join(folder, "heatmap.png");
  writeFileSync(baseline, before);
  if (after) writeFileSync(candidate, after);
  const result = spawnSync(process.execPath, [comparator, baseline, candidate, heatmap], { encoding: "utf8" });
  return { ...result, heatmap };
}

test("identical decoded pixels pass across different PNG encodings", t => {
  const before = png(rows, 0);
  const after = png(rows, 9);
  assert.notDeepEqual(before, after);
  const result = compare(t, before, after);
  assert.equal(result.status, 0, result.stderr);
  assert.match(result.stdout, /0 changed pixels, box none/);
});

test("one changed channel fails and marks exactly that pixel in the heatmap", t => {
  const candidate = png([rows[0], [...unchanged, 20, 40, 61, 255]]);
  const result = compare(t, png(rows), candidate);
  assert.equal(result.status, 1, result.stderr);
  assert.match(result.stdout, /1 changed pixel, box x=1 y=1 width=1 height=1/);

  const black = [0, 0, 0, 255];
  const magenta = [255, 0, 255, 255];
  const expected = png([[...black, ...black], [...black, ...magenta]]);
  const check = compare(t, expected, readFileSync(result.heatmap));
  assert.equal(check.status, 0, check.stdout + check.stderr);
});

test("differences in alpha and in RGB under zero alpha count as pixel changes", t => {
  const before = png([[30, 60, 90, 0, ...unchanged]]);
  const after = png([[31, 60, 90, 0, 20, 40, 60, 254]]);
  const result = compare(t, before, after);
  assert.equal(result.status, 1, result.stderr);
  assert.match(result.stdout, /2 changed pixels, box x=0 y=0 width=2 height=1/);
});

test("a dimension mismatch fails even when overlapping pixels match", t => {
  const result = compare(t, png(rows), png([[...unchanged], [...unchanged]]));
  assert.equal(result.status, 1, result.stderr);
  assert.match(result.stdout, /Size mismatch: 2x2 vs 1x2/);
  assert.match(result.stdout, /2 changed pixels, box x=1 y=0 width=1 height=2/);
});

test("a missing capture fails with the missing filename", t => {
  const result = compare(t, png(rows));
  assert.equal(result.status, 2);
  assert.match(result.stderr, /ENOENT.*after\.png/);
});

test("an image larger than the texture limit fails instead of comparing zeroed pixels", t => {
  const oversized = png([Array(65_536 * 4).fill(0)]);
  const result = compare(t, oversized, oversized);
  assert.equal(result.status, 2);
  assert.match(result.stderr, /Could not read PNG pixels \(WebGL error /);
});

test("the CLI requires the two captures and a heatmap path", () => {
  const result = spawnSync(process.execPath, [comparator], { encoding: "utf8" });
  assert.equal(result.status, 2);
  assert.match(result.stderr, /Usage: .* BASE\.png CANDIDATE\.png HEATMAP\.png/);
});

const singletonFiles = [
  "se3-18.5/en/single-question.png",
  "se3-18.5/en/single-note.png",
  "se3-18.5/zh-Hans/single-question.png",
  "se3-18.5/zh-Hans/single-note.png",
  "16promax-18.5/en/single-question.png",
  "16promax-18.5/en/single-note.png",
  "16promax-18.5/zh-Hans/single-question.png",
  "16promax-18.5/zh-Hans/single-note.png",
];

function singletonFolders(t) {
  const root = mkdtempSync(join(tmpdir(), "ah-ios-singleton-test-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const base = join(root, "base");
  const candidate = join(root, "candidate");
  for (const [folder, level] of [[base, 0], [candidate, 9]]) {
    for (const file of singletonFiles) {
      const path = join(folder, file);
      mkdirSync(dirname(path), { recursive: true });
      writeFileSync(path, png(rows, level));
    }
    writeFileSync(join(folder, "manifest.json"), "{}\n");
  }
  return { base, candidate, heatmaps: join(root, "diffs") };
}

function compareSingletons({ base, candidate }, extra = []) {
  return spawnSync(process.execPath, [singleton, "compare", base, candidate, ...extra], { encoding: "utf8" });
}

for (const side of ["base", "candidate"]) {
  test(`the matrix rejects a missing image in the ${side} directory`, t => {
    const folders = singletonFolders(t);
    const absent = join(folders[side], singletonFiles[0]);
    unlinkSync(absent);
    const result = compareSingletons(folders);
    assert.equal(result.status, 2);
    assert.ok(result.stderr.includes(`Missing PNG: ${absent}`));
    assert.equal(result.stdout, "");
  });
}

test("the matrix rejects an unexpected PNG even in another folder", t => {
  const folders = singletonFolders(t);
  const extra = join(folders.candidate, "unexpected", "extra.PNG");
  mkdirSync(dirname(extra));
  writeFileSync(extra, png(rows));
  const result = compareSingletons(folders);
  assert.equal(result.status, 2);
  assert.ok(result.stderr.includes(`Unexpected PNG: ${extra}`));
  assert.equal(result.stdout, "");
});

test("the matrix reports all pairs and saves only the differing pair's heatmap", t => {
  const folders = singletonFolders(t);
  const changed = singletonFiles[4];
  writeFileSync(join(folders.candidate, changed), png([rows[0], [...unchanged, 20, 40, 61, 255]]));
  const result = compareSingletons(folders, ["--heatmaps", folders.heatmaps]);
  assert.equal(result.status, 1, result.stderr);
  const lines = result.stdout.trim().split("\n");
  assert.equal(lines.length, 9);
  assert.equal(lines.at(-1), "7/8 identical");
  for (const file of singletonFiles.filter(file => file !== changed)) {
    assert.ok(lines.includes(`${file}: 0 changed pixels, box none (device pixels)`));
  }
  const heatmapFile = "16promax-18.5/en/single-question.heatmap.png";
  const heatmap = join(folders.heatmaps, heatmapFile);
  assert.ok(lines.includes(`${changed}: 1 changed pixel, box x=1 y=1 width=1 height=1 (device pixels) · Heatmap: ${heatmap}`));
  assert.deepEqual(readdirSync(folders.heatmaps, { recursive: true }).filter(path => path.endsWith(".png")), [heatmapFile]);
});

test("the matrix exits zero for eight identical pairs", t => {
  const folders = singletonFolders(t);
  const result = compareSingletons(folders);
  assert.equal(result.status, 0, result.stderr);
  assert.deepEqual(result.stdout.trim().split("\n"), [
    ...singletonFiles.map(file => `${file}: 0 changed pixels, box none (device pixels)`),
    "8/8 identical",
  ]);
  assert.equal(existsSync(`${folders.candidate}-heatmaps`), false);
});
