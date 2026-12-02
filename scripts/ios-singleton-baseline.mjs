#!/usr/bin/env node
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { copyFileSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { basename, dirname, join, relative, resolve, sep } from "node:path";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";
import { takeLock } from "./ios-ui-gate.mjs";

const repo = fileURLToPath(new URL("../", import.meta.url));
const scripts = fileURLToPath(new URL("./", import.meta.url));
const devices = [
  { key: "se3-18.5", name: "AH-Gate-SE3-18.5", model: "iPhone SE (3rd generation)", scale: 2, pointSize: [375, 667] },
  { key: "16promax-18.5", name: "AH-Gate-16ProMax-18.5", model: "iPhone 16 Pro Max", scale: 3, pointSize: [440, 956] },
];
const languages = ["en", "zh-Hans"];
const pages = [
  {
    name: "single-question", test: "AskHumanDirectAskUITests/testSingleQuestionBaseline",
    scene: "direct", requestID: "req-direct-short", createdAt: "2026-01-01T12:04:30Z",
  },
  {
    name: "single-note", test: "AskHumanNoteUITests/testSingleNoteBaseline",
    scene: "noteGroupSingle", requestID: "req-note-group-1", createdAt: "2026-01-01T11:59:00Z",
  },
];
const settings = {
  appearance: "light",
  dynamicType: "large",
  orientation: "portrait",
  timeZone: "UTC",
  fixtureNow: "2026-01-01T12:05:00Z",
  statusBar: { time: "09:41", dataNetwork: "wifi", wifiBars: 3, cellularBars: 4, carrier: "", batteryLevel: 100, batteryState: "discharging" },
  renderer: "web",
  masks: [],
};
const matrix = devices.flatMap(device => languages.flatMap(language => pages.map(page => ({
  device, language, page, file: `${device.key}/${language}/${page.name}.png`,
}))));

const usage = `Usage:
  node scripts/ios-singleton-baseline.mjs capture --out DIR [--filter IMAGE_PATH_SUBSTRING]
  node scripts/ios-singleton-baseline.mjs compare BASE_DIR CAND_DIR [--heatmaps DIR]`;

function run(command, args, { codes = [0], stdio = "pipe", env = process.env } = {}) {
  const result = spawnSync(command, args, { cwd: repo, env, stdio, encoding: "utf8" });
  if (result.error) throw result.error;
  if (!codes.includes(result.status)) {
    const detail = (result.stderr || result.stdout || "").trim();
    throw new Error(`${command} ${args.join(" ")} exited ${result.status ?? result.signal}${detail ? `\n${detail}` : ""}`);
  }
  return result;
}

function simctl(args, options) {
  return run("xcrun", ["simctl", ...args], options);
}

function checkMachine() {
  run(process.execPath, [join(scripts, "machine-health.mjs")], { codes: [0, 1], stdio: "inherit" });
  const active = run("pgrep", ["-x", "xcodebuild"], { codes: [0, 1] });
  if (active.status === 0) throw new Error(`An xcodebuild is already running (PID ${active.stdout.trim()}).`);
}

function resolveDevices() {
  const inventory = JSON.parse(simctl(["list", "--json"]).stdout);
  const runtime = inventory.runtimes.find(runtime => runtime.name === "iOS 18.5" && runtime.isAvailable);
  if (!runtime) throw new Error("The iOS 18.5 simulator runtime is missing or unavailable.");
  const available = inventory.devices[runtime.identifier] ?? [];
  const byKey = new Map();
  for (const { key, name, model, scale, pointSize } of devices) {
    const matches = available.filter(device => device.name === name && device.isAvailable);
    if (matches.length !== 1) {
      throw new Error(`Expected one available simulator named ${name} on iOS 18.5, found ${matches.length}.`);
    }
    const [{ udid, state, deviceTypeIdentifier }] = matches;
    const deviceType = inventory.devicetypes.find(type => type.identifier === deviceTypeIdentifier);
    if (deviceType?.name !== model) throw new Error(`Simulator ${name} must use device type ${model}.`);
    byKey.set(key, { state, device: { name, model, udid, scale, pointSize } });
  }
  return { os: `${runtime.name} (${runtime.buildversion})`, byKey };
}

function captureCell(cell, simulator, out, temp, label) {
  const { file, language, page } = cell;
  const { udid, pointSize, scale } = simulator.device;
  const shots = join(temp, file.slice(0, -4));
  const gateLog = `${label}.log`;
  const inherited = { stdio: "inherit" };
  const { time, dataNetwork, wifiBars, cellularBars, carrier, batteryState, batteryLevel } = settings.statusBar;

  // A second app launch in one boot can change the system Home indicator's color.
  checkMachine();
  if (simulator.state !== "Shutdown") simctl(["shutdown", udid]);
  simctl(["boot", udid]);
  try {
    simctl(["bootstatus", udid, "-b"], inherited);
    simctl(["ui", udid, "appearance", settings.appearance]);
    simctl(["ui", udid, "content_size", settings.dynamicType]);
    simctl([
      "status_bar", udid, "override", "--time", time, "--dataNetwork", dataNetwork,
      "--wifiMode", "active", "--wifiBars", String(wifiBars),
      "--cellularMode", "active", "--cellularBars", String(cellularBars), "--operatorName", carrier,
      "--batteryState", batteryState, "--batteryLevel", String(batteryLevel),
    ]);
    checkMachine();
    run(process.execPath, [
      join(scripts, "ios-ui-gate.mjs"), "--udid", udid, "--name", label, "--no-reboot", "--",
      `-only-testing:AskHumanUITests/${page.test}`,
    ], { ...inherited, env: { ...process.env, TEST_RUNNER_AH_UI_LANG: language, TEST_RUNNER_AH_UI_SHOTS: shots } });
  } finally {
    simctl(["shutdown", udid]);
    simulator.state = "Shutdown";
  }

  const png = readFileSync(join(shots, `${page.name}.png`));
  const pixelSize = [png.readUInt32BE(16), png.readUInt32BE(20)];
  const expected = pointSize.map(points => points * scale);
  if (pixelSize.join("x") !== expected.join("x")) {
    throw new Error(`${file} is ${pixelSize.join("x")}, expected ${expected.join("x")} px.`);
  }
  const target = join(out, file);
  mkdirSync(dirname(target), { recursive: true });
  writeFileSync(target, png);
  return {
    file, language, device: simulator.device, pixelSize, sha256: createHash("sha256").update(png).digest("hex"), gateLog,
    scene: page.scene, requestID: page.requestID, createdAt: page.createdAt,
  };
}

function capture(out, filter) {
  const selected = matrix.filter(cell => cell.file.includes(filter));
  if (selected.length === 0) throw new Error(`No baseline images match ${JSON.stringify(filter)}.`);
  const lockDir = join(tmpdir(), "askhuman-ios-singleton-baseline.lock");
  const lock = takeLock(lockDir);
  if (!lock.ok) throw new Error("An iOS singleton baseline capture is already running.");
  try {
    const { os, byKey } = resolveDevices();
    checkMachine();
    const xcode = run("xcodebuild", ["-version"]).stdout.split("\n")[0].replace(/^Xcode /, "");
    const commit = run("git", ["rev-parse", "HEAD"]).stdout.trim();
    const temp = mkdtempSync(join(tmpdir(), "askhuman-ios-singleton-capture-"));
    const runID = `ios-singleton-${Date.now()}-${process.pid}`;
    try {
      const images = selected.map((cell, index) => {
        console.log(`Capturing ${index + 1}/${selected.length} ${cell.file}`);
        return captureCell(cell, byKey.get(cell.device.key), out, temp, `${runID}-${index + 1}`);
      });
      writeFileSync(join(out, "manifest.json"), JSON.stringify({
        capture: basename(out), commit, source: "Working tree at capture time", os, xcode, ...settings,
        languages: [...new Set(images.map(image => image.language))], images,
      }, null, 2) + "\n");
      console.log(`Captured ${images.length} images in ${out}`);
    } finally {
      rmSync(temp, { recursive: true, force: true });
    }
  } finally {
    rmSync(lockDir, { recursive: true, force: true });
  }
  return 0;
}

function checkInventory(dir) {
  const images = new Set(readdirSync(dir, { recursive: true, withFileTypes: true })
    .filter(entry => !entry.isDirectory() && /\.png$/i.test(entry.name))
    .map(entry => relative(dir, join(entry.parentPath, entry.name)).split(sep).join("/")));
  const errors = matrix.filter(({ file }) => !images.delete(file)).map(({ file }) => `Missing PNG: ${join(dir, file)}`);
  return [...errors, ...[...images].sort().map(file => `Unexpected PNG: ${join(dir, file)}`)];
}

function compare(base, candidate, heatmaps) {
  const errors = [base, candidate].flatMap(checkInventory);
  if (errors.length > 0) throw new Error(errors.join("\n"));
  const temp = mkdtempSync(join(tmpdir(), "askhuman-ios-singleton-compare-"));
  const scratch = join(temp, "heatmap.png");
  let differences = 0;
  try {
    for (const { file } of matrix) {
      const result = run(process.execPath, [
        join(scripts, "ios-baseline-compare.mjs"), join(base, file), join(candidate, file), scratch,
      ], { codes: [0, 1] });
      const summary = result.stdout.trim().split("\n").filter(line => !line.startsWith("Heatmap: ")).join(" · ");
      if (result.status === 1) {
        const target = join(heatmaps, file.replace(/\.png$/, ".heatmap.png"));
        mkdirSync(dirname(target), { recursive: true });
        copyFileSync(scratch, target);
        differences++;
        console.log(`${file}: ${summary} · Heatmap: ${target}`);
      } else {
        console.log(`${file}: ${summary}`);
      }
    }
  } finally {
    rmSync(temp, { recursive: true, force: true });
  }
  console.log(`${matrix.length - differences}/${matrix.length} identical`);
  return differences > 0 ? 1 : 0;
}

try {
  const [mode, ...args] = process.argv.slice(2);
  if (mode === "capture") {
    const { values } = parseArgs({ args, options: { out: { type: "string" }, filter: { type: "string", default: "" } } });
    if (!values.out) throw new Error(usage);
    process.exitCode = capture(resolve(values.out), values.filter);
  } else if (mode === "compare") {
    const { values, positionals } = parseArgs({ args, allowPositionals: true, options: { heatmaps: { type: "string" } } });
    if (positionals.length !== 2) throw new Error(usage);
    const [base, candidate] = positionals.map(dir => resolve(dir));
    process.exitCode = compare(base, candidate, values.heatmaps ? resolve(values.heatmaps) : `${candidate}-heatmaps`);
  } else {
    throw new Error(usage);
  }
} catch (error) {
  console.error(`ios-singleton-baseline: ${error.message}`);
  process.exitCode = 2;
}
