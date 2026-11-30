import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, utimesSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

import {
  createLogParser,
  crashReportsInWindow,
  formatEvent,
  formatReport,
  gateVerdict,
  judgeFailures,
  parseArgs,
  parseLog,
  summarizeWebLog,
  takeLock,
  xcodebuildArgs,
} from "./ios-ui-gate.mjs";

const script = fileURLToPath(new URL("./ios-ui-gate.mjs", import.meta.url));

// Lines in the shapes xcodebuild prints them (copied from real runs, shortened). The runner crashed once, so the
// closing `Executed` line covers only its last launch.
const LOG = `
Test Suite 'All tests' started at 2026-11-30 16:37:40.000.
Test Suite 'AskHumanUITests.xctest' started at 2026-11-30 16:37:40.001.
Test Suite 'AskHumanBarUITests' started at 2026-11-30 16:37:40.002.
Test Case '-[AskHumanUITests.AskHumanBarUITests testOne]' started.
Test Case '-[AskHumanUITests.AskHumanBarUITests testOne]' passed (3.100 seconds).
Test Case '-[AskHumanUITests.AskHumanBarUITests testTwo]' started.
/Users/me/ios/AskHumanUITests/AskHumanBarUITests.swift:309: error: -[AskHumanUITests.AskHumanBarUITests testTwo] : XCTAssertTrue failed - the bar is below the keyboard
Test Case '-[AskHumanUITests.AskHumanBarUITests testTwo]' failed (4.200 seconds).
Test Suite 'AskHumanBarUITests' failed at 2026-11-30 16:37:48.000.
\t Executed 2 tests, with 1 failure (0 unexpected) in 7.300 (7.310) seconds
Test Suite 'AskHumanWebUITests' started at 2026-11-30 16:37:48.001.
Test Case '-[AskHumanUITests.AskHumanWebUITests testAPage]' started.
<unknown>:0: error: -[AskHumanUITests.AskHumanWebUITests testAPage] : Failed to synthesize event: no keyboard focus
Test Case '-[AskHumanUITests.AskHumanWebUITests testAPage]' failed (66.260 seconds).
Restarting after unexpected exit, crash, or test timeout; summary will include totals from previous launches.
Test Case '-[AskHumanUITests.AskHumanWebUITests testALink]' started.
Test Case '-[AskHumanUITests.AskHumanWebUITests testALink]' passed (11.650 seconds).
Test Case '-[AskHumanUITests.AskHumanWebUITests testSkipped]' skipped (0.002 seconds).
Test Suite 'AskHumanWebUITests' failed at 2026-11-30 16:39:10.000.
\t Executed 2 tests, with 1 test skipped and 0 failures (0 unexpected) in 11.700 (11.710) seconds
Test Suite 'AskHumanUITests.xctest' failed at 2026-11-30 16:39:10.100.
\t Executed 2 tests, with 1 test skipped and 0 failures (0 unexpected) in 11.700 (11.720) seconds
Test Suite 'All tests' failed at 2026-11-30 16:39:10.200.
\t Executed 2 tests, with 1 test skipped and 0 failures (0 unexpected) in 11.700 (11.730) seconds
** TEST FAILED **
`;

test("totals come from the individual test lines, not from the last `Executed` line", () => {
  const summary = parseLog(LOG);
  assert.equal(summary.cases, 5);
  assert.equal(summary.passed, 2);
  assert.equal(summary.failed, 2);
  assert.equal(summary.skipped, 1);
  assert.equal(summary.restarts, 1);
  assert.equal(summary.finish, "TEST FAILED");
});

test("a failed test carries its first error, with the place when there is one", () => {
  const [bar, web] = parseLog(LOG).failures;
  assert.deepEqual(
    { cls: bar.cls, test: bar.test, seconds: bar.seconds, where: bar.where },
    { cls: "AskHumanBarUITests", test: "testTwo", seconds: 4.2, where: "AskHumanBarUITests.swift:309" },
  );
  assert.match(bar.message, /the bar is below the keyboard/);
  assert.equal(web.where, "");
  assert.match(web.message, /Failed to synthesize event/);
});

test("the run's window is read from the suite timestamps", () => {
  const summary = parseLog(LOG);
  assert.equal(summary.windowStart, "2026-11-30 16:37:40");
  assert.equal(summary.windowEnd, "2026-11-30 16:39:10");
});

test("events: a failed test, a finished class and a restart, but nothing for the bundle or the whole run", () => {
  const parser = createLogParser();
  const events = LOG.split("\n").map((line) => parser.push(line)).filter(Boolean);
  assert.deepEqual(
    events.map((e) => e.kind === "suite" ? `suite ${e.name} ${e.tests}/${e.failures}` : e.kind),
    ["failed", "suite AskHumanBarUITests 2/1", "failed", "restart", "suite AskHumanWebUITests 2/0"],
  );
  assert.match(formatEvent(events[0]), /✗ AskHumanBarUITests\.testTwo {2}4\.2 s/);
  assert.match(formatEvent(events[1]), /✗ AskHumanBarUITests：2 条 · 1 失败/);
  assert.match(formatEvent(events[4]), /✓ AskHumanWebUITests：2 条 · 跳过 1 · 0 失败/);
});

test("NUL bytes in the output do not break the lines", () => {
  const summary = parseLog("Test Case '-[AskHumanUITests.A testB]' pa\0ssed (1.0 seconds).\n");
  assert.equal(summary.passed, 1);
});

test("the Web evidence counts launches, reloads, watchdogs and the intentional short timeout apart", () => {
  const web = summarizeWebLog([
    "2026-11-30 14:09:58.845 Df AskHuman[56410:952e685] [com.naituw.humaninloop.ios:web-markdown] loading the page (load 1)",
    "2026-11-30 14:09:59.516 Df AskHuman[56410:952e685] [com.naituw.humaninloop.ios:web-markdown] the page is ready",
    "2026-11-30 14:09:59.750 Df AskHuman[56410:952e685] [com.naituw.humaninloop.ios:web-markdown] loading the page (load 2)",
    "2026-11-30 14:10:59.760 Df AskHuman[56410:952e685] [com.naituw.humaninloop.ios:web-markdown] using the native renderer: the page did not draw within 60.0 seconds",
    "2026-11-30 14:11:10.000 Df AskHuman[56500:952e685] [com.naituw.humaninloop.ios:web-markdown] loading the page (load 1)",
    "2026-11-30 14:11:10.100 Df AskHuman[56500:952e685] [com.naituw.humaninloop.ios:web-markdown] using the native renderer: the page did not draw within 0.05 seconds",
  ].join("\n"));
  assert.equal(web.launches, 2);
  assert.equal(web.reloads, 1);
  assert.equal(web.ready, 1);
  assert.equal(web.longWatchdogs, 1);
  assert.deepEqual(web.fallbacks, [
    ["the page did not draw within 60.0 seconds", 1],
    ["the page did not draw within 0.05 seconds", 1],
  ]);
});

test("the judgement describes the failures next to the Web evidence and never excuses them", () => {
  const failed = (seconds) => ({ failures: Array.from({ length: 1 }, () => ({ seconds })), failed: 1 });
  const none = { failures: [], failed: 0 };
  const quiet = { longWatchdogs: 0 };
  const stuck = { longWatchdogs: 1 };
  assert.equal(judgeFailures(none, quiet, []), null);
  assert.match(judgeFailures(none, stuck, []), /没有用例因此失败/);
  assert.match(judgeFailures(failed(66), stuck, ["a.ips"]), /很可能是模拟器的 WebContent 进程崩溃.*1 份 WebContent 崩溃报告|1 份 WebContent 崩溃报告.*很可能是模拟器的 WebContent 进程崩溃/);
  assert.match(judgeFailures(failed(4), stuck, []), /没有对得上的证据/);
  assert.match(judgeFailures(failed(66), quiet, []), /没有对得上的证据/);
});

test("the verdict is strict: any failure fails, an empty run is not a pass", () => {
  assert.deepEqual(gateVerdict(parseLog(LOG), 65), { pass: false, code: 1, reason: "2 条失败" });
  assert.equal(gateVerdict({ failed: 0, cases: 0 }, 0).code, 3);
  assert.equal(gateVerdict({ failed: 0, cases: 10 }, 65).code, 3);
  assert.deepEqual(gateVerdict({ failed: 0, cases: 10 }, 0), { pass: true, code: 0, reason: "" });
  assert.equal(gateVerdict({ failed: 0, cases: 10 }).pass, true);
});

test("the report lists the failures and the evidence, and says FAIL when a test failed", () => {
  const summary = parseLog(LOG);
  const report = formatReport({
    meta: { device: "AH-Gate · iOS 26.2 · UDID", tools: "Xcode 27.2 · macOS 27.2.1" },
    summary,
    xcodebuildStatus: 65,
    web: summarizeWebLog("[x:web-markdown] loading the page (load 1)\n[x:web-markdown] using the native renderer: the page did not draw within 60.0 seconds"),
    crashReports: ["com.apple.WebKit.WebContent-2026-11-30-141543.ips"],
    elapsedSeconds: 8100,
    logPath: "/tmp/x.log",
  });
  assert.match(report, /^门禁：FAIL（2 条失败）/);
  assert.match(report, /通过 2 · 失败 2 · 跳过 1 · 共 5 条 · 用时 2 小时 15 分/);
  assert.match(report, /AskHumanWebUITests\.testAPage {2}66\.3 s/);
  assert.match(report, /测试进程重启 1 次（失败或崩溃的用例之后/);
  assert.doesNotMatch(report, /比失败数多/);
  assert.match(report, /WebContent 崩溃报告 1 份/);
  assert.match(report, /判断：.*很可能是模拟器的 WebContent 进程崩溃/);
  assert.match(report, /日志：\/tmp\/x\.log/);
});

test("a restart beyond the failures is called out as a crash outside any test", () => {
  const summary = parseLog([
    "Test Case '-[M.C testA]' started.",
    "Test Case '-[M.C testA]' passed (1.0 seconds).",
    "Restarting after unexpected exit, crash, or test timeout; summary will include totals from previous launches.",
    "Test Case '-[M.C testB]' passed (1.0 seconds).",
  ].join("\n"));
  assert.equal(summary.failed, 0);
  assert.equal(summary.restarts, 1);
  assert.match(formatReport({ summary, xcodebuildStatus: 0 }), /测试进程重启 1 次.*比失败数多 1 次/);
});

test("arguments: the simulator, the label, the flags and what goes to xcodebuild", () => {
  assert.deepEqual(parseArgs([], {}), { udid: null, name: null, reboot: true, dryRun: false, report: null, extra: ["-only-testing:AskHumanUITests"] });
  assert.equal(parseArgs([], { AH_UI_SIM: "ENV-UDID" }).udid, "ENV-UDID");
  const opts = parseArgs(["--udid", "U", "--name", "n", "--no-reboot", "--dry-run", "--", "-only-testing:AskHumanUITests/AskHumanEndedUITests"], { AH_UI_SIM: "ENV-UDID" });
  assert.equal(opts.udid, "U");
  assert.equal(opts.name, "n");
  assert.equal(opts.reboot, false);
  assert.equal(opts.dryRun, true);
  assert.deepEqual(opts.extra, ["-only-testing:AskHumanUITests/AskHumanEndedUITests"]);
  assert.throws(() => parseArgs(["--bogus"], {}), /unknown option --bogus/);
  assert.throws(() => parseArgs(["--udid"], {}), /needs a value/);
});

test("the xcodebuild command names the simulator and keeps the flags the suite needs", () => {
  const args = xcodebuildArgs("UDID-1", ["-only-testing:AskHumanUITests/AskHumanBarUITests"]);
  assert.equal(args[0], "test");
  assert.ok(args.includes("platform=iOS Simulator,id=UDID-1"));
  assert.ok(args.includes("CODE_SIGNING_ALLOWED=NO"));
  assert.deepEqual(args.slice(args.indexOf("-parallel-testing-enabled"), args.indexOf("-parallel-testing-enabled") + 2), ["-parallel-testing-enabled", "NO"]);
  assert.equal(args.at(-1), "-only-testing:AskHumanUITests/AskHumanBarUITests");
});

test("one session per simulator: a live owner keeps the lock, a dead one is taken over", () => {
  const root = mkdtempSync(path.join(os.tmpdir(), "ah-gate-lock-"));
  try {
    const dir = path.join(root, "x.lock");
    assert.deepEqual(takeLock(dir, { pid: 111 }), { ok: true });
    const busy = takeLock(dir, { pid: 222, isAlive: (pid) => pid === 111 });
    assert.equal(busy.ok, false);
    assert.equal(busy.owner.pid, 111);
    assert.deepEqual(takeLock(dir, { pid: 222, isAlive: () => false }), { ok: true });
    assert.equal(takeLock(dir, { pid: 333, isAlive: (pid) => pid === 222 }).owner.pid, 222);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("crash reports count when they were written or touched during the run", () => {
  const dir = mkdtempSync(path.join(os.tmpdir(), "ah-gate-crash-"));
  try {
    const at = (name, seconds) => {
      const file = path.join(dir, name);
      writeFileSync(file, "{}");
      utimesSync(file, seconds, seconds);
    };
    at("com.apple.WebKit.WebContent-2026-11-30-141543.ips", 1500);
    at("com.apple.WebKit.WebContent-2026-11-29-041913.ips", 1600);
    at("com.apple.WebKit.WebContent-2026-11-29-000000.ips", 900);
    at("com.apple.WebKit.Networking-2026-11-30-141543.ips", 1500);
    mkdirSync(path.join(dir, "Retired"));
    assert.deepEqual(crashReportsInWindow(dir, 1000 * 1000, 2000 * 1000), [
      "com.apple.WebKit.WebContent-2026-11-29-041913.ips",
      "com.apple.WebKit.WebContent-2026-11-30-141543.ips",
    ]);
    assert.deepEqual(crashReportsInWindow(path.join(dir, "missing"), 0, 1e12), []);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("the command line: --help prints the usage, a bad option is refused with exit 2", () => {
  const help = spawnSync(process.execPath, [script, "--help"], { encoding: "utf8" });
  assert.equal(help.status, 0);
  assert.match(help.stdout, /usage: node scripts\/ios-ui-gate\.mjs/);
  const bad = spawnSync(process.execPath, [script, "--bogus"], { encoding: "utf8" });
  assert.equal(bad.status, 2);
  assert.match(bad.stderr, /unknown option --bogus/);
});

test("--report reads a log and exits with the verdict", () => {
  const dir = mkdtempSync(path.join(os.tmpdir(), "ah-gate-report-"));
  try {
    const file = path.join(dir, "run.log");
    writeFileSync(file, LOG);
    const failing = spawnSync(process.execPath, [script, "--report", file], { encoding: "utf8" });
    assert.equal(failing.status, 1);
    assert.match(failing.stdout, /^门禁：FAIL（2 条失败）/);
    writeFileSync(file, "Test Case '-[AskHumanUITests.A testB]' passed (1.0 seconds).\n** TEST SUCCEEDED **\n");
    const passing = spawnSync(process.execPath, [script, "--report", file], { encoding: "utf8" });
    assert.equal(passing.status, 0);
    assert.match(passing.stdout, /^门禁：PASS/);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});
