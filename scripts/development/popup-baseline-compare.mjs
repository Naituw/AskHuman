import { readFile, readdir } from "node:fs/promises";
import { join } from "node:path";
import { parseArgs } from "node:util";
import { withChrome } from "./popup-baseline-browser.mjs";
import { comparePngs, compareSnapshots, parseKinds } from "./popup-baseline-diff.mjs";

const FILE_KINDS = new Map([
  ["dom.json", ["dom"]], ["rects.json", ["rects", "scroll"]], ["state.json", ["state"]], ["png", ["pixels"]],
]);
const DETAIL_LIMIT = 5;
const usage = "Usage: node scripts/development/popup-baseline-compare.mjs BASE_DIR CAND_DIR [--kinds dom,rects,scroll,state,pixels] [--filter SUBSTRING] [--raw-mixed-focus]";

async function main() {
  const { positionals: paths, values } = parseArgs({
    allowPositionals: true,
    options: { kinds: { type: "string" }, filter: { type: "string" }, help: { type: "boolean" }, "raw-mixed-focus": { type: "boolean" } },
  });
  if (values.help) {
    console.log(usage);
    return;
  }
  if (paths.length !== 2) throw new Error(usage);
  const kinds = parseKinds(values.kinds);
  const inventories = await Promise.all(paths.map(async path => new Set(await readdir(path))));
  const cellSets = inventories.map(files => new Set([...files].flatMap(file => {
    const suffix = [...FILE_KINDS.keys()].find(ext => file.endsWith(`.${ext}`));
    return suffix ? [file.slice(0, -suffix.length - 1)] : [];
  })));
  const names = [...new Set(cellSets.flatMap(set => [...set]))].filter(name => name.includes(values.filter ?? "")).sort();
  if (!names.length) throw new Error("No matching popup baseline cells found");
  const suffixes = [...FILE_KINDS].filter(([, types]) => types.some(type => kinds.has(type))).map(([ext]) => ext);

  const differences = new Map();
  const totals = new Map();
  const excludedShells = { cells: 0, base: 0, candidate: 0 };
  async function compare(evaluate) {
    for (const name of names) {
      const groups = new Map();
      const report = (kind, detail) => {
        if (!groups.has(kind)) groups.set(kind, { count: 0, details: [] });
        const group = groups.get(kind);
        group.count++;
        if (group.details.length < DETAIL_LIMIT) group.details.push(detail);
        totals.set(kind, (totals.get(kind) ?? 0) + 1);
      };
      const absent = paths.filter((_, i) => !cellSets[i].has(name));
      if (absent.length) {
        report("files", `cell missing from ${absent.join(" and ")}`);
        differences.set(name, groups);
        continue;
      }
      const snapshots = [{}, {}];
      for (const ext of suffixes) {
        const file = `${name}.${ext}`;
        const missing = paths.filter((_, i) => !inventories[i].has(file));
        if (missing.length) {
          report("files", `${file} missing from ${missing.join(" and ")}`);
          continue;
        }
        const [a, b] = await Promise.all(paths.map(path => readFile(join(path, file))));
        if (ext === "png") {
          if (a.equals(b)) continue;
          const pixels = await evaluate(`(${comparePngs})(${JSON.stringify(a.toString("base64"))}, ${JSON.stringify(b.toString("base64"))})`);
          if (pixels) report("pixels", `${pixels.count} differing pixels, box x=${pixels.x} y=${pixels.y} width=${pixels.width} height=${pixels.height} (device pixels)`);
        } else {
          const key = ext.slice(0, -5);
          snapshots[0][key] = JSON.parse(a);
          snapshots[1][key] = JSON.parse(b);
        }
      }
      const shells = compareSnapshots(...snapshots, report, kinds, name, { rawMixedFocus: values["raw-mixed-focus"] });
      if (shells) {
        excludedShells.cells++;
        excludedShells.base += shells.base;
        excludedShells.candidate += shells.candidate;
      }
      if (groups.size) differences.set(name, groups);
    }
  }
  if (kinds.has("pixels")) await withChrome(({ evaluate }) => compare(evaluate));
  else await compare();

  if (excludedShells.cells) {
    console.log(`Group rects excluded shell elements in ${excludedShells.cells} cells (base ${excludedShells.base}, candidate ${excludedShells.candidate})`);
  }
  if (!differences.size) {
    console.log(`${names.length} cells, no differences`);
    return;
  }
  const formatCounts = groups => [...groups].map(([kind, count]) => `${kind} ${count}`).join(", ");
  console.log(`${differences.size}/${names.length} cells differ (${formatCounts(totals)})`);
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
