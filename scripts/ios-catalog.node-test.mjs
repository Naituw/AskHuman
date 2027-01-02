import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { copyFileSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

const ios = fileURLToPath(new URL("../ios", import.meta.url));
const resources = "AskHuman/Resources";
const notes = ["Note · no reply needed", "Away report · no reply needed"];
const catalog = name => readFileSync(join(ios, resources, name + ".xcstrings"), "utf8");

// Recreate the compiler inputs from the checked-in keys so CI can exercise the real generator without Xcode.
function fixture(t) {
  const dir = mkdtempSync(join(tmpdir(), "askhuman-catalog-"));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const script = join(dir, "Tools/make-catalog.py");
  mkdirSync(dirname(script));
  copyFileSync(join(ios, "Tools/make-catalog.py"), script);
  function emit(project, target, keys) {
    const out = join(dir, "build/DerivedData/Build/Intermediates.noindex", project + ".build",
      "Debug-iphonesimulator", target + ".build", "Objects-normal/arm64");
    mkdirSync(out, { recursive: true });
    writeFileSync(join(out, "Labels.stringsdata"), JSON.stringify({
      source: "Labels.swift", tables: { Localizable: keys.map(key => ({ key })) },
    }));
  }
  const entries = JSON.parse(catalog("Localizable")).strings;
  const keys = Object.keys(entries)
    .filter(key => entries[key]?.extractionState !== "manual" && key !== "image.annotate.deleteMark" && !notes.includes(key));
  emit("AskHuman", "AskHumanNotification", [keys.pop()]);
  emit("AskHuman", "AskHuman", keys);
  const run = (...args) => spawnSync(process.platform === "win32" ? "python" : "python3",
    ["-X", "utf8", script, ...args], { encoding: "utf8" });
  return { emit, run, output: name => join(dir, resources, name + ".xcstrings") };
}

test("the iOS generator reproduces both catalogs with and without Swift package extraction", t => {
  const { emit, run, output } = fixture(t);
  const built = run();
  assert.equal(built.status, 0, built.stderr || built.stdout);
  for (const name of ["Localizable", "InfoPlist", "AppShortcuts"]) {
    assert.deepEqual(JSON.parse(readFileSync(output(name))), JSON.parse(catalog(name)));
  }
  emit("AskHumanKit", "AHCore-t", notes);
  const checked = run("--check");
  assert.equal(checked.status, 0, checked.stderr || checked.stdout);
  emit("AskHumanKit", "AHCore-t", [...notes, "Missing package label"]);
  const missing = run();
  assert.equal(missing.status, 1);
  assert.match(missing.stdout, /missing zh-Hans: 'Missing package label'/);
  emit("AskHumanKit", "AHCore-t", [notes[0]]);
  assert.match(run("--check").stdout, /translation without a source key: 'Away report · no reply needed'/);
});

test("catalog check reports drift without rewriting an existing translation", t => {
  const { run, output } = fixture(t);
  const built = run();
  assert.equal(built.status, 0, built.stderr || built.stdout);
  const file = output("Localizable");
  const app = JSON.parse(readFileSync(file));
  app.strings["HTML preview"].localizations["zh-Hans"].stringUnit.value = "Changed in Xcode";
  const changed = JSON.stringify(app);
  writeFileSync(file, changed);
  const result = run("--check");
  assert.equal(result.status, 1);
  assert.match(result.stdout, /Localizable.xcstrings differs/);
  assert.equal(readFileSync(file, "utf8"), changed);
});

test("an untracked permission or English label stops regeneration before either catalog is overwritten", t => {
  const { run, output } = fixture(t);
  const built = run();
  assert.equal(built.status, 0, built.stderr || built.stdout);
  const info = JSON.parse(catalog("InfoPlist"));
  info.strings.NSNewUsageDescription = info.strings.NSCameraUsageDescription;
  const app = JSON.parse(catalog("Localizable"));
  app.strings.Note.localizations.en = app.strings["image.annotate.arrow"].localizations.en;
  const before = [JSON.stringify(app), JSON.stringify(info)];
  writeFileSync(output("Localizable"), before[0]);
  writeFileSync(output("InfoPlist"), before[1]);
  const result = run();
  assert.equal(result.status, 1);
  assert.match(result.stdout, /NSNewUsageDescription/);
  assert.match(result.stdout, /Note.*en/);
  assert.equal(readFileSync(output("Localizable"), "utf8"), before[0]);
  assert.equal(readFileSync(output("InfoPlist"), "utf8"), before[1]);
});
