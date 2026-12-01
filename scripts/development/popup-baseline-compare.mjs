import { readFile, readdir } from "node:fs/promises";
import { join } from "node:path";
import { withChrome } from "./popup-baseline-browser.mjs";
import { comparePngs, compareSnapshots } from "./popup-baseline-diff.mjs";

const SUFFIXES = ["dom.json", "rects.json", "state.json", "png"];
const DETAIL_LIMIT = 5;
const usage = "Usage: node scripts/development/popup-baseline-compare.mjs BASE_DIR CAND_DIR";

async function main() {
  const paths = process.argv.slice(2);
  if (paths.length === 1 && paths[0] === "--help") {
    console.log(usage);
    return;
  }
  if (paths.length !== 2) throw new Error(usage);
  const inventories = await Promise.all(paths.map(async path => new Set(await readdir(path))));
  const names = new Set();
  for (const files of inventories) {
    for (const file of files) {
      const suffix = SUFFIXES.find(ext => file.endsWith(`.${ext}`));
      if (suffix) names.add(file.slice(0, -suffix.length - 1));
    }
  }
  if (!names.size) throw new Error("No popup baseline cells found");

  const differences = new Map();
  const totals = new Map();
  await withChrome(async ({ evaluate }) => {
    for (const name of [...names].sort()) {
      const groups = new Map();
      const report = (kind, detail) => {
        if (!groups.has(kind)) groups.set(kind, { count: 0, details: [] });
        const group = groups.get(kind);
        group.count++;
        if (group.details.length < DETAIL_LIMIT) group.details.push(detail);
        totals.set(kind, (totals.get(kind) ?? 0) + 1);
      };
      const snapshots = [{}, {}];
      for (const ext of SUFFIXES) {
        const file = `${name}.${ext}`;
        const missing = paths.filter((_, i) => !inventories[i].has(file));
        if (missing.length) {
          report("files", `${file} missing from ${missing.join(" and ")}`);
          continue;
        }
        const [a, b] = await Promise.all(paths.map(path => readFile(join(path, file))));
        if (ext === "png") {
          const pixels = await evaluate(`(${comparePngs})(${JSON.stringify(a.toString("base64"))}, ${JSON.stringify(b.toString("base64"))})`);
          if (pixels) report("pixels", `${pixels.count} differing pixels, box x=${pixels.x} y=${pixels.y} width=${pixels.width} height=${pixels.height} (device pixels)`);
        } else {
          const key = ext.slice(0, -5);
          snapshots[0][key] = JSON.parse(a);
          snapshots[1][key] = JSON.parse(b);
        }
      }
      compareSnapshots(...snapshots, report);
      if (groups.size) differences.set(name, groups);
    }
  });

  if (!differences.size) {
    console.log(`${names.size} cells, no differences`);
    return;
  }
  const formatCounts = groups => [...groups].map(([kind, count]) => `${kind} ${count}`).join(", ");
  console.log(`${differences.size}/${names.size} cells differ (${formatCounts(totals)})`);
  for (const [name, groups] of differences) {
    console.log(`\n${name} (${formatCounts([...groups].map(([kind, group]) => [kind, group.count]))})`);
    for (const [kind, { count, details }] of groups) {
      for (const detail of details) console.log(`  ${kind}  ${detail}`);
      if (count > details.length) console.log(`  ${kind}  … ${count - details.length} more`);
    }
  }
  process.exitCode = 1;
}

main().catch(error => { console.error(error.message); process.exitCode = 1; });
