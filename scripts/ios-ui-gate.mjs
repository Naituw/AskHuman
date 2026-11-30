#!/usr/bin/env node
// Runs the iOS UI regression (the AskHumanUITests target) as a gate.
//
// The whole suite takes about 2.5 hours, so the run has to be a background job that says what it is doing, can
// not be started twice on one simulator, starts from a freshly booted simulator, and ends in a verdict nobody has to
// read a two-hour log to reach. This script does the parts around `xcodebuild test`:
//
//   - one session per simulator (a lock), and a refusal to start when the machine is thrashing;
//   - shutdown + boot of the simulator before the run, and removal of a stale UI-test runner from it;
//   - a progress line per finished test class and one line per failed test, as they happen;
//   - totals counted from the individual `Test Case` lines (xcodebuild's own `Executed N tests` line only covers the
//     last launch of the test runner, and the runner relaunches after every crash);
//   - for the failures, the evidence about the one known environmental failure: the simulator's WebContent process
//     crashing, which leaves a Markdown page undrawn until the app's 60 s watchdog (docs/overview-ios.md).
//
// The verdict is strict: any failed test fails the gate. The Web evidence is printed next to the failures so a human
// can decide; it never turns a failure into a pass.
//
//   node scripts/ios-ui-gate.mjs --udid <UDID> [--name <label>] [--no-reboot] [--dry-run] [-- <xcodebuild args>]
//   node scripts/ios-ui-gate.mjs --report <log> [--udid <UDID>]
//
// Run it in the tool's background mode (Shell `block_until_ms: 0`) and read its output now and then. Exit code: 0 the
// gate passed, 1 a test failed, 2 refused to start (arguments, a session already running, machine thrashing),
// 3 the tests did not run (build error, nothing matched the filter).
//
// Extra arguments after `--` go to xcodebuild; without any, the whole `AskHumanUITests` target runs. Environment
// variables such as TEST_RUNNER_AH_UI_LANG=zh-Hans or TEST_RUNNER_AH_UI_SHOTS=<dir> reach the tests as usual.

import { spawn, spawnSync } from "node:child_process";
import { createWriteStream, existsSync, mkdirSync, readFileSync, readdirSync, rmSync, statSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import { StringDecoder } from "node:string_decoder";
import { fileURLToPath } from "node:url";

const here = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = path.resolve(here, "..");

// The UI-test runner app that `xcodebuild test` installs; one left over from an earlier build runs that build's tests.
const RUNNER_BUNDLE_ID = "com.naituw.humaninloop.ios.uitests.xctrunner";
// The app's own log of how it draws a Markdown page (ios/AskHuman/Views/Markdown/WebPage.swift).
const WEB_LOG_PREDICATE = 'subsystem == "com.naituw.humaninloop.ios" AND category == "web-markdown"';
// The UI tests run the app with a 60 s page watchdog; the app's own default is shorter. A page that waited at least this
// long for the watchdog was not slow, it never drew.
const LONG_WATCHDOG_SECONDS = 30;
// A failed test that ran at least this long waited for that watchdog (60 s plus the test's own overhead).
const WATCHDOG_FAILURE_SECONDS = 55;

// ===== Log parsing =====

const CASE_LINE = /^Test Case '-\[(?:([^\s.]+)\.)?(\S+) ([^\s\]]+)\]' (passed|failed|skipped) \(([\d.]+) seconds\)\.?\s*$/;
const ERROR_LINE = /^(.*?):(\d+): error: -\[(?:[^\s.]+\.)?(\S+) ([^\s\]]+)\] : (.*)$/;
const SUITE_LINE = /^Test Suite '([^']+)' (passed|failed) at (\d{4}-\d\d-\d\d \d\d:\d\d:\d\d)/;
const SUITE_START_LINE = /^Test Suite '([^']+)' started at (\d{4}-\d\d-\d\d \d\d:\d\d:\d\d)/;
const EXECUTED_LINE = /^\s*Executed (\d+) tests?, with (?:(\d+) tests? skipped and )?(\d+) failures? \((\d+) unexpected\) in ([\d.]+) \(([\d.]+)\) seconds/;
const RESTART_LINE = /^Restarting after unexpected exit, crash, or test timeout/;
const FINISH_LINE = /^\*\* (TEST SUCCEEDED|TEST FAILED|TEST EXECUTE FAILED|BUILD FAILED|BUILD SUCCEEDED) \*\*/;

function isClassSuite(name) {
  return !name.endsWith(".xctest") && name !== "All tests" && name !== "Selected tests";
}

// Feeds on xcodebuild's output one line at a time. `push` returns an event worth printing while the run goes on (a
// failed test, a finished class, a runner restart) or null. `summary` is valid at any point, also for a log of a run that
// is still going.
export function createLogParser() {
  const cases = [];
  const firstErrors = new Map();
  const classOf = new Map();
  let restarts = 0;
  let finish = null;
  let pendingSuite = null;
  let windowStart = null;
  let windowEnd = null;

  function noteTime(time) {
    if (!windowStart || time < windowStart) windowStart = time;
    if (!windowEnd || time > windowEnd) windowEnd = time;
  }

  return {
    push(line) {
      let m = CASE_LINE.exec(line);
      if (m) {
        const [, , cls, test, status, seconds] = m;
        const key = `${cls}.${test}`;
        const entry = { cls, test, status, seconds: Number(seconds) };
        const error = firstErrors.get(key);
        if (status === "failed" && error) Object.assign(entry, error);
        cases.push(entry);
        classOf.set(cls, (classOf.get(cls) ?? 0) + 1);
        return status === "failed" ? { kind: "failed", ...entry } : null;
      }
      m = ERROR_LINE.exec(line);
      if (m) {
        const [, file, lineNo, cls, test, message] = m;
        const key = `${cls}.${test}`;
        if (!firstErrors.has(key)) {
          const where = file.startsWith("<") ? "" : `${path.basename(file)}:${lineNo}`;
          firstErrors.set(key, { where, message: message.trim() });
        }
        return null;
      }
      m = SUITE_START_LINE.exec(line);
      if (m) {
        noteTime(m[2]);
        return null;
      }
      m = SUITE_LINE.exec(line);
      if (m) {
        noteTime(m[3]);
        pendingSuite = isClassSuite(m[1]) ? { name: m[1], status: m[2] } : null;
        return null;
      }
      m = EXECUTED_LINE.exec(line);
      if (m && pendingSuite) {
        const suite = pendingSuite;
        pendingSuite = null;
        return {
          kind: "suite",
          name: suite.name,
          status: suite.status,
          tests: Number(m[1]),
          skipped: Number(m[2] ?? 0),
          failures: Number(m[3]),
          seconds: Number(m[5]),
        };
      }
      if (RESTART_LINE.test(line)) {
        restarts++;
        return { kind: "restart" };
      }
      m = FINISH_LINE.exec(line);
      if (m) finish = m[1];
      return null;
    },
    summary() {
      const passed = cases.filter((c) => c.status === "passed").length;
      const skipped = cases.filter((c) => c.status === "skipped").length;
      const failures = cases.filter((c) => c.status === "failed");
      return {
        cases: cases.length,
        passed,
        skipped,
        failed: failures.length,
        failures,
        restarts,
        finish,
        windowStart,
        windowEnd,
      };
    },
  };
}

export function parseLog(text) {
  const parser = createLogParser();
  for (const line of text.replace(/\0/g, "").split("\n")) parser.push(line);
  return parser.summary();
}

// ===== The Web evidence =====

// The app's `web-markdown` log lines from the simulator, as `log show --style compact` prints them.
export function summarizeWebLog(text) {
  let launches = 0;
  let reloads = 0;
  let ready = 0;
  let longWatchdogs = 0;
  const fallbacks = new Map();
  for (const line of String(text ?? "").split("\n")) {
    if (/loading the page \(load 1\)/.test(line)) launches++;
    else if (/loading the page \(load [2-9]\)/.test(line)) reloads++;
    else if (/the page is ready/.test(line)) ready++;
    const m = /using the native renderer: (.*)$/.exec(line);
    if (m) {
      const reason = m[1].trim();
      fallbacks.set(reason, (fallbacks.get(reason) ?? 0) + 1);
      const waited = /did not draw within ([\d.]+) seconds/.exec(reason);
      if (waited && Number(waited[1]) >= LONG_WATCHDOG_SECONDS) longWatchdogs++;
    }
  }
  return { launches, reloads, ready, longWatchdogs, fallbacks: [...fallbacks] };
}

// macOS keeps one crash report per crash signature and only touches an existing one when the same crash comes again, so
// a report whose modification time falls in the run is a crash of the run (several crashes may share one report).
export function crashReportsInWindow(dir, startMs, endMs) {
  if (!existsSync(dir)) return [];
  const found = [];
  for (const name of readdirSync(dir)) {
    if (!/^com\.apple\.WebKit\.WebContent-.*\.ips$/.test(name)) continue;
    const mtime = statSync(path.join(dir, name)).mtimeMs;
    if (mtime >= startMs && mtime <= endMs) found.push(name);
  }
  return found.sort();
}

// What the failures and the Web evidence say together. It only ever describes; the verdict does not read it.
export function judgeFailures(summary, web, crashReports) {
  const waited = summary.failures.filter((f) => f.seconds >= WATCHDOG_FAILURE_SECONDS);
  if (summary.failed === 0 && web.longWatchdogs === 0) return null;
  if (summary.failed === 0) {
    return `${web.longWatchdogs} 个网页等满看门狗才改用原生渲染，但没有用例因此失败。`;
  }
  if (waited.length > 0 && web.longWatchdogs > 0) {
    const crashed = crashReports.length > 0 ? `，并有 ${crashReports.length} 份 WebContent 崩溃报告` : "";
    return `${summary.failed} 条失败里有 ${waited.length} 条用了 ≥ ${WATCHDOG_FAILURE_SECONDS} 秒，与 ${web.longWatchdogs} 个网页等满看门狗相符${crashed}：这些失败很可能是模拟器的 WebContent 进程崩溃（环境），不是 App；用上面的日志命令核对，其余失败照常处理。`;
  }
  return "失败与网页崩溃没有对得上的证据，按用例本身的失败处理。";
}

// ===== Verdict and report =====

export function gateVerdict(summary, xcodebuildStatus) {
  if (summary.failed > 0) return { pass: false, code: 1, reason: `${summary.failed} 条失败` };
  if (summary.cases === 0) return { pass: false, code: 3, reason: "没有执行任何用例（-only-testing 的过滤写错，或没能编译）" };
  if (xcodebuildStatus !== 0 && xcodebuildStatus !== undefined) {
    return { pass: false, code: 3, reason: `xcodebuild 退出码 ${xcodebuildStatus}，但没有失败的用例` };
  }
  return { pass: true, code: 0, reason: "" };
}

function minutes(seconds) {
  const total = Math.round(seconds);
  const h = Math.floor(total / 3600);
  const m = Math.floor((total % 3600) / 60);
  return h > 0 ? `${h} 小时 ${m} 分` : `${m} 分 ${total % 60} 秒`;
}

export function formatReport({ meta, summary, xcodebuildStatus, web, crashReports, elapsedSeconds, logPath }) {
  const verdict = gateVerdict(summary, xcodebuildStatus);
  const lines = [];
  lines.push(`门禁：${verdict.pass ? "PASS" : "FAIL"}${verdict.reason ? `（${verdict.reason}）` : ""}`);
  const counts = `通过 ${summary.passed} · 失败 ${summary.failed} · 跳过 ${summary.skipped} · 共 ${summary.cases} 条`;
  lines.push(`  ${counts}${elapsedSeconds != null ? ` · 用时 ${minutes(elapsedSeconds)}` : ""}`);
  if (meta?.device) lines.push(`  ${meta.device}${meta.tools ? ` · ${meta.tools}` : ""}`);
  if (summary.restarts > 0) {
    // xcodebuild restarts the test runner after a failed or crashed test and goes on with the rest, so a restart per
    // failure is normal (every failure of four earlier runs had exactly one); a restart beyond that was a crash or a
    // timeout outside any test.
    const extra = summary.restarts - summary.failed;
    lines.push(`  测试进程重启 ${summary.restarts} 次（失败或崩溃的用例之后 xcodebuild 会重启它再接着跑）${extra > 0 ? `；比失败数多 ${extra} 次，多出的是用例之外的崩溃或超时，看日志里的 Restarting 行` : ""}`);
  }
  if (summary.failed > 0) {
    lines.push("失败的用例：");
    for (const f of summary.failures) {
      lines.push(`  ${f.cls}.${f.test}  ${f.seconds.toFixed(1)} s${f.where ? `  ${f.where}` : ""}`);
      if (f.message) lines.push(`      ${f.message.length > 200 ? `${f.message.slice(0, 200)}…` : f.message}`);
    }
  }
  if (web) {
    const reasons = web.fallbacks.map(([reason, n]) => `${n} × ${reason}`).join("；");
    lines.push(`网页（模拟器日志 web-markdown）：启动 ${web.launches} 次，进程结束后重载 ${web.reloads} 次，改用原生渲染 ${web.fallbacks.reduce((a, [, n]) => a + n, 0)} 次${reasons ? `（${reasons}）` : ""}`);
    if (crashReports) lines.push(`WebContent 崩溃报告 ${crashReports.length} 份（本机所有模拟器，窗口内新写或被重复崩溃更新的）${crashReports.length ? `：${crashReports.join("、")}` : ""}`);
    const judgement = judgeFailures(summary, web, crashReports ?? []);
    if (judgement) lines.push(`判断：${judgement}`);
  }
  if (logPath) lines.push(`日志：${logPath}`);
  return lines.join("\n");
}

export function formatEvent(event) {
  if (event.kind === "failed") {
    const detail = event.message ? `  ${event.where ? `${event.where} ` : ""}${event.message.slice(0, 160)}` : "";
    return `✗ ${event.cls}.${event.test}  ${event.seconds.toFixed(1)} s${detail}`;
  }
  if (event.kind === "suite") {
    const skipped = event.skipped > 0 ? ` · 跳过 ${event.skipped}` : "";
    return `${event.failures > 0 ? "✗" : "✓"} ${event.name}：${event.tests} 条${skipped} · ${event.failures} 失败 · ${Math.round(event.seconds)} s`;
  }
  if (event.kind === "restart") return "! 测试进程已重启（失败或崩溃的用例之后 xcodebuild 会这样），接着跑后面的用例";
  return "";
}

// ===== Arguments, lock =====

export function parseArgs(argv, env = process.env) {
  const opts = { udid: env.AH_UI_SIM ?? null, name: null, reboot: true, dryRun: false, report: null, extra: [] };
  for (let i = 0; i < argv.length; i++) {
    const arg = argv[i];
    const value = () => {
      if (i + 1 >= argv.length) throw new Error(`${arg} needs a value`);
      return argv[++i];
    };
    if (arg === "--") {
      opts.extra = argv.slice(i + 1);
      break;
    } else if (arg === "--udid") opts.udid = value();
    else if (arg === "--name") opts.name = value();
    else if (arg === "--report") opts.report = value();
    else if (arg === "--no-reboot") opts.reboot = false;
    else if (arg === "--dry-run") opts.dryRun = true;
    else if (arg === "--help" || arg === "-h") opts.help = true;
    else throw new Error(`unknown option ${arg} (xcodebuild arguments go after --)`);
  }
  if (opts.extra.length === 0) opts.extra = ["-only-testing:AskHumanUITests"];
  return opts;
}

export function xcodebuildArgs(udid, extra) {
  return [
    "test",
    "-project", "ios/AskHuman.xcodeproj",
    "-scheme", "AskHuman",
    "-destination", `platform=iOS Simulator,id=${udid}`,
    "-derivedDataPath", "ios/build/DerivedData",
    "CODE_SIGNING_ALLOWED=NO",
    "-parallel-testing-enabled", "NO",
    "-collect-test-diagnostics", "never",
    ...extra,
  ];
}

function pidIsAlive(pid) {
  try {
    process.kill(pid, 0);
    return true;
  } catch (error) {
    return error.code === "EPERM";
  }
}

// A lock directory holds the pid of its session. One whose process is gone (the run was killed) is taken over.
export function takeLock(dir, { pid = process.pid, isAlive = pidIsAlive } = {}) {
  const info = () => {
    try {
      return JSON.parse(readFileSync(path.join(dir, "info.json"), "utf8"));
    } catch {
      return null;
    }
  };
  try {
    mkdirSync(dir);
  } catch (error) {
    if (error.code !== "EEXIST") throw error;
    const owner = info();
    if (owner && isAlive(owner.pid)) return { ok: false, owner };
    rmSync(dir, { recursive: true, force: true });
    try {
      mkdirSync(dir);
    } catch (again) {
      if (again.code === "EEXIST") return { ok: false, owner: info() };
      throw again;
    }
  }
  writeFileSync(path.join(dir, "info.json"), JSON.stringify({ pid, startedAt: new Date().toISOString() }));
  return { ok: true };
}

// ===== Running =====

function sh(command, args, options = {}) {
  return spawnSync(command, args, { encoding: "utf8", maxBuffer: 512 * 1024 * 1024, ...options });
}

function localStamp(date) {
  const p = (n) => String(n).padStart(2, "0");
  return `${date.getFullYear()}-${p(date.getMonth() + 1)}-${p(date.getDate())} ${p(date.getHours())}:${p(date.getMinutes())}:${p(date.getSeconds())}`;
}

function describeDevice(udid) {
  const listed = sh("xcrun", ["simctl", "list", "devices", "-j"]);
  if (listed.status !== 0) return null;
  const all = JSON.parse(listed.stdout).devices;
  for (const [runtime, devices] of Object.entries(all)) {
    const hit = devices.find((d) => d.udid === udid);
    if (!hit) continue;
    const version = /\.(?:iOS)-(\d+)-(\d+)/.exec(runtime);
    return { name: hit.name, state: hit.state, os: version ? `iOS ${version[1]}.${version[2]}` : runtime, available: hit.isAvailable !== false };
  }
  return null;
}

function toolVersions() {
  const xcode = sh("xcodebuild", ["-version"]).stdout?.split("\n")[0]?.trim();
  const mac = sh("sw_vers", ["-productVersion"]).stdout?.trim();
  return [xcode, mac ? `macOS ${mac}` : null].filter(Boolean).join(" · ");
}

function freshBoot(udid) {
  sh("xcrun", ["simctl", "shutdown", udid]);
  const boot = sh("xcrun", ["simctl", "bootstatus", udid, "-b"]);
  if (boot.status !== 0) throw new Error(`the simulator did not boot: ${(boot.stderr || boot.stdout).trim()}`);
}

function removeStaleRunner(udid) {
  sh("xcrun", ["simctl", "terminate", udid, RUNNER_BUNDLE_ID]);
  sh("xcrun", ["simctl", "uninstall", udid, RUNNER_BUNDLE_ID]);
}

function webEvidence(udid, startMs, endMs) {
  const log = sh("xcrun", [
    "simctl", "spawn", udid, "log", "show",
    "--start", localStamp(new Date(Math.floor(startMs / 1000) * 1000)),
    "--end", localStamp(new Date(Math.ceil(endMs / 1000) * 1000 + 1000)),
    "--style", "compact", "--predicate", WEB_LOG_PREDICATE,
  ]);
  if (log.status !== 0) return null;
  return summarizeWebLog(log.stdout);
}

const crashDir = path.join(os.homedir(), "Library", "Logs", "DiagnosticReports");

function usage() {
  return "usage: node scripts/ios-ui-gate.mjs --udid <UDID> [--name <label>] [--no-reboot] [--dry-run] [-- <xcodebuild args>]\n" +
    "       node scripts/ios-ui-gate.mjs --report <log> [--udid <UDID>]";
}

async function reportFromLog(opts) {
  const text = readFileSync(opts.report, "utf8");
  const summary = parseLog(text);
  let web = null;
  let crashReports = null;
  let elapsedSeconds = null;
  if (summary.windowStart && summary.windowEnd) {
    const toMs = (stamp) => new Date(stamp.replace(" ", "T")).getTime();
    elapsedSeconds = (toMs(summary.windowEnd) - toMs(summary.windowStart)) / 1000;
    if (opts.udid && process.platform === "darwin") {
      web = webEvidence(opts.udid, toMs(summary.windowStart), toMs(summary.windowEnd));
      crashReports = crashReportsInWindow(crashDir, toMs(summary.windowStart), toMs(summary.windowEnd));
    }
  }
  console.log(formatReport({ summary, web, crashReports, elapsedSeconds, logPath: opts.report }));
  return gateVerdict(summary).code;
}

async function runGate(opts) {
  if (process.platform !== "darwin") throw new Error("the iOS UI tests need macOS");
  if (!opts.udid) throw new Error("give the dedicated simulator with --udid <UDID> (or AH_UI_SIM); see `xcrun simctl list devices`");
  const device = describeDevice(opts.udid);
  if (!device) throw new Error(`no simulator ${opts.udid}`);
  if (!device.available) throw new Error(`simulator ${opts.udid} is not available`);
  const meta = { device: `${device.name} · ${device.os} · ${opts.udid}`, tools: toolVersions() };
  const args = xcodebuildArgs(opts.udid, opts.extra);

  if (opts.dryRun) {
    console.log(`ios-ui-gate（dry run）：${meta.device} · ${meta.tools}`);
    console.log(`  ${opts.reboot ? "先 shutdown + boot 模拟器" : "不重启模拟器"}，卸载旧的 UI 测试 runner`);
    console.log(`  xcodebuild ${args.map((arg) => (/\s/.test(arg) ? JSON.stringify(arg) : arg)).join(" ")}`);
    return 0;
  }

  const lockDir = path.join(os.tmpdir(), `askhuman-ui-gate-${opts.udid}.lock`);
  const lock = takeLock(lockDir);
  if (!lock.ok) {
    console.error(`另一个门禁会话正占着这台模拟器（pid ${lock.owner?.pid}，${lock.owner?.startedAt ?? "时间未知"}）；同一台模拟器同时只跑一个。`);
    return 2;
  }
  let child = null;
  const release = () => rmSync(lockDir, { recursive: true, force: true });
  for (const signal of ["SIGINT", "SIGTERM"]) {
    process.on(signal, () => {
      child?.kill("SIGTERM");
      release();
      process.exit(130);
    });
  }

  try {
    const health = sh(process.execPath, [path.join(here, "machine-health.mjs")]);
    if (health.status === 2) {
      console.error(`${health.stdout.trim()}\n机器在抖（thrashing），同一件事会慢十倍以上；先释放内存再跑。`);
      return 2;
    }
    if (health.status === 1) console.log(`${health.stdout.trim().split("\n")[0]}（继续跑，会慢一些）`);

    console.log(`ios-ui-gate：${meta.device} · ${meta.tools}`);
    if (opts.reboot) {
      console.log("重启模拟器…");
      freshBoot(opts.udid);
    }
    removeStaleRunner(opts.udid);

    const logDir = path.join(repoRoot, "ios", "build", "ui-gate");
    mkdirSync(logDir, { recursive: true });
    const stamp = localStamp(new Date()).replace(/[-: ]/g, "").replace(/^(\d{8})(\d{6})$/, "$1-$2");
    const logPath = path.join(logDir, `${opts.name ?? stamp}.log`);
    const logFile = createWriteStream(logPath);
    console.log(`日志：${logPath}`);

    const parser = createLogParser();
    const startedMs = Date.now();
    child = spawn("xcodebuild", args, { cwd: repoRoot, stdio: ["ignore", "pipe", "pipe"] });
    const feeds = [child.stdout, child.stderr].map((stream) => {
      const decoder = new StringDecoder("utf8");
      let rest = "";
      const eat = (line) => {
        const event = parser.push(line);
        if (event) console.log(formatEvent(event));
      };
      stream.on("data", (chunk) => {
        const text = decoder.write(chunk).replace(/\0/g, "");
        logFile.write(text);
        const lines = (rest + text).split("\n");
        rest = lines.pop();
        lines.forEach(eat);
      });
      return () => {
        if (rest) eat(rest);
        rest = "";
      };
    });
    const status = await new Promise((resolve, reject) => {
      child.on("error", reject);
      child.on("close", resolve);
    });
    feeds.forEach((flush) => flush());
    await new Promise((resolve) => logFile.end(resolve));

    const endedMs = Date.now();
    const summary = parser.summary();
    const web = webEvidence(opts.udid, startedMs, endedMs);
    const crashReports = crashReportsInWindow(crashDir, startedMs, endedMs);
    const report = formatReport({ meta, summary, xcodebuildStatus: status, web, crashReports, elapsedSeconds: (endedMs - startedMs) / 1000, logPath });
    console.log(report);
    writeFileSync(logPath.replace(/\.log$/, ".report.txt"), `${report}\n`);
    const verdict = gateVerdict(summary, status);
    if (verdict.code === 3) {
      const tail = readFileSync(logPath, "utf8").trim().split("\n").slice(-15).join("\n");
      console.log(`日志末尾：\n${tail}`);
    }
    return verdict.code;
  } finally {
    release();
  }
}

async function main() {
  let opts;
  try {
    opts = parseArgs(process.argv.slice(2));
  } catch (error) {
    console.error(`${error.message}\n${usage()}`);
    process.exitCode = 2;
    return;
  }
  if (opts.help) {
    console.log(usage());
    return;
  }
  try {
    process.exitCode = opts.report ? await reportFromLog(opts) : await runGate(opts);
  } catch (error) {
    console.error(`ios-ui-gate: ${error.message}`);
    process.exitCode = 2;
  }
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  await main();
}
