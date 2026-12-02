import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdir, writeFile } from "node:fs/promises";
import os from "node:os";
import { join } from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import { fileURLToPath } from "node:url";
import { gzipSync } from "node:zlib";
import { runScenario, withChrome, withVite } from "./popup-baseline-browser.mjs";

const root = fileURLToPath(new URL("../..", import.meta.url));
const output = process.env.POPUP_E5_OUT ?? "/tmp/rp-codex/p3-5-e5";
const probe = process.argv.includes("--probe");
const typing = "rollbackplan";
const cadence = 80;
const pane = '.inbox-request:not([inert])';
const noteEditor = `${pane} [data-note-reply="n10"] textarea`;
const questionEditor = `${pane} .question-pane[data-note-member="q1"] textarea`;
const sampleOrder = [
  { group: "A", target: "question" },
  { group: "B", target: "note" },
  { group: "C", target: "note" },
  { group: "C", target: "question" },
];
const quantile = (values, p) => {
  const sorted = [...values].sort((a, b) => a - b);
  assert.ok(sorted.length);
  const at = (sorted.length - 1) * p;
  return sorted[Math.floor(at)] + (sorted[Math.ceil(at)] - sorted[Math.floor(at)]) * (at - Math.floor(at));
};
const sum = values => values.reduce((total, value) => total + value, 0);
const idOf = ({ group, target }) => `${group}-${target}`;
const precision = value => Number(value.toFixed(3));
const write = (file, value) => writeFile(file, JSON.stringify(value, null, 2) + "\n");

await mkdir(output, { recursive: true });
async function health(path) {
  const result = spawnSync(process.execPath, [join(root, "scripts/machine-health.mjs")], { cwd: root, encoding: "utf8" });
  if (result.error) throw result.error;
  await writeFile(path, `load average: ${os.loadavg().join(", ")}\nmachine-health exit: ${result.status}\n${result.stdout}${result.stderr}`);
  if (result.status === 2) {
    console.error(`Machine is thrashing. See ${path}`);
    process.exitCode = 2;
    return false;
  }
  assert.ok(result.status === 0 || result.status === 1);
  return true;
}

async function stopTrace(client, path) {
  const { events, send } = client;
  const done = new Promise(resolve => events.addEventListener("Tracing.tracingComplete", event => resolve(event.detail), { once: true }));
  await send("Tracing.end");
  const { stream, dataLossOccurred } = await done;
  assert.equal(dataLossOccurred, false, "Chrome dropped trace data");
  const pieces = [];
  for (let ended = false; !ended;) {
    const part = await send("IO.read", { handle: stream });
    pieces.push(part.base64Encoded ? Buffer.from(part.data, "base64") : Buffer.from(part.data));
    ended = part.eof;
  }
  await send("IO.close", { handle: stream });
  const trace = Buffer.concat(pieces);
  await writeFile(path, gzipSync(trace));
  return JSON.parse(trace).traceEvents;
}

function traceTiming(trace, state, kind) {
  const marks = new Map(trace.filter(event => event.name.startsWith("e5:") && event.cat.includes("blink.user_timing"))
    .map(event => [event.name, event]));
  const frameEvents = trace.filter(event => event.name === "DrawFrame" && event.ph !== "E").sort((a, b) => a.ts - b.ts);
  const presentations = trace.filter(event => event.name === "AnimationFrame::Presentation");
  const paints = trace.filter(event => event.name === "Paint" && event.ph === "X").sort((a, b) => a.ts - b.ts);
  function mark(name) {
    const point = marks.get("e5:" + name);
    assert.ok(point, `Missing e5:${name} in the Chrome trace`);
    return point;
  }
  function paintFollowing(name) {
    const point = mark(name);
    const paint = paints.find(event => event.ts >= point.ts && event.pid === point.pid && event.tid === point.tid);
    assert.ok(paint, `Chrome did not paint after ${name}`);
    const following = frameEvents.find(event => event.pid === point.pid && event.ts >= paint.ts + paint.dur);
    assert.ok(following, `Chrome did not draw a compositor frame after ${name}`);
    const presentation = presentations.find(event => event.pid === point.pid && event.ts >= following.ts
      && event.args.begin_frame_id.sequence_number === following.args.frameSeqId);
    assert.ok(presentation, `Chrome did not present the drawn frame after ${name}`);
    return { renderMarkUs: point.ts, paintUs: paint.ts, drawUs: following.ts, presentationUs: presentation.ts };
  }
  if (kind === "startup") {
    const first = paintFollowing("partial-eligible");
    const complete = paintFollowing("complete-eligible");
    return {
      first, complete,
      initToFirst: (first.presentationUs - mark("init-first").ts) / 1000,
      initToComplete: (complete.presentationUs - mark("init-first").ts) / 1000,
      readyToComplete: (complete.presentationUs - mark("ready").ts) / 1000,
    };
  }
  const inputFrames = state.inputs.map((_, index) => {
    const frame = paintFollowing(`input-frame-${index}`);
    const keyTime = mark(`key-${index}`).ts;
    const inputTime = mark(`input-${index}`).ts;
    return { ...frame, keyUs: keyTime, inputUs: inputTime, latency: (frame.presentationUs - inputTime) / 1000,
      keyToPaint: (frame.presentationUs - keyTime) / 1000 };
  });
  return { inputFrames, inputToPaint: inputFrames.map(frame => frame.latency) };
}

function summarize(id, trials, kind) {
  if (kind === "startup") {
    const complete = trials.map(trial => trial.timing.readyToComplete);
    const total = trials.map(trial => trial.timing.initToComplete);
    return { id, trials: trials.length, firstP50: quantile(trials.map(trial => trial.timing.initToFirst), 0.5),
      completeP50: quantile(complete, 0.5), completeP95: quantile(complete, 0.95),
      initToCompleteP50: quantile(total, 0.5), initToCompleteP95: quantile(total, 0.95),
      spread: quantile(complete, 0.9) - quantile(complete, 0.1),
      largeSpread: quantile(complete, 0.9) > quantile(complete, 0.1) * 1.5 && quantile(complete, 0.9) - quantile(complete, 0.1) > 16.7 };
  }
  const latencies = trials.flatMap(trial => trial.timing.inputToPaint);
  const medians = trials.map(trial => quantile(trial.timing.inputToPaint, 0.5));
  const frames = trials.flatMap(trial => trial.frameGaps);
  const keys = trials.flatMap(trial => trial.raw.keys);
  return { id, trials: trials.length, inputCount: latencies.length, median: quantile(latencies, 0.5), p95: quantile(latencies, 0.95),
    frames: frames.length, over16_7: frames.filter(gap => gap > 16.7).length, over33: frames.filter(gap => gap > 33).length,
    over50: frames.filter(gap => gap > 50).length, longTaskTime: sum(trials.flatMap(trial => trial.longTasks.map(task => task.duration))),
    keydown: keys.filter(event => event.type === "keydown").length,
    keyup: keys.filter(event => event.type === "keyup").length,
    inputs: keys.filter(event => event.type === "input").length,
    prevented: keys.filter(event => event.prevented).length,
    spread: quantile(medians, 0.9) - quantile(medians, 0.1),
    largeSpread: quantile(medians, 0.9) > quantile(medians, 0.1) * 1.5 && quantile(medians, 0.9) - quantile(medians, 0.1) > 8 };
}

function budget(rows, kind) {
  const get = id => rows.find(row => row.id === id);
  if (kind === "startup") {
    const ratio = get("C-question").completeP50 / get("B-note").completeP50;
    return [{ pair: "C/B complete", ratio, pass: ratio <= 1.5 }];
  }
  return [["C-note", "B-note"], ["C-question", "A-question"]].map(([mixed, control]) => {
    const c = get(mixed), x = get(control);
    const medianRatio = c.median / x.median;
    const p95Ratio = c.p95 / x.p95;
    const extraOver50 = c.over50 - x.over50;
    return { pair: `${mixed}/${control}`, medianRatio, p95Ratio, extraOver50,
      pass: medianRatio <= 1.25 && p95Ratio <= 1.25 && extraOver50 <= 2 };
  });
}

const startupHealth = await health(join(output, "machine-before.log"));
if (startupHealth) await withVite(root, base => withChrome(async client => {
  const { send, evaluate, navigate, events } = client;
  await send("Runtime.enable");
  const errors = [];
  events.addEventListener("Runtime.exceptionThrown", ({ detail }) => errors.push(detail.exceptionDetails.exception?.description ?? detail.exceptionDetails.text));
  events.addEventListener("Runtime.consoleAPICalled", ({ detail }) => {
    if (detail.type === "error" || detail.type === "warning") errors.push(detail.args.map(arg => arg.value ?? arg.description).join(" "));
  });
  await send("Emulation.setDeviceMetricsOverride", { width: 900, height: 720, deviceScaleFactor: 1, mobile: false });
  await send("Emulation.setEmulatedMedia", { features: [{ name: "prefers-reduced-motion", value: "reduce" }] });
  await write(join(output, "environment.json"), { chrome: await send("Browser.getVersion"), platform: os.platform(),
    release: os.release(), cpu: os.cpus()[0].model, cores: os.cpus().length, memory: os.totalmem(),
    window: { width: 900, height: 720, dpr: 1, theme: "light", language: "en", reducedMotion: true }, cadence,
    characters: typing, warmups: probe ? 0 : 3, measured: probe ? 1 : 15 });
  const selector = text => `document.querySelector(${JSON.stringify(text)})`;
  const wait = condition => evaluate(`(async () => {
    const deadline = performance.now() + 7000;
    while (!(${condition})) {
      if (performance.now() >= deadline) throw new Error(${JSON.stringify("Timed out: " + condition)});
      await new Promise(requestAnimationFrame);
    }
  })()`);
  const click = target => runScenario(client, [{ click: target }], wait);
  const paint = () => evaluate("new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve)))");
  async function open({ group, target }, diagnostic) {
    const url = new URL("prototype/popup-note-group-live.html", base);
    const params = { inputExperiment: group, target, theme: "light" };
    if (diagnostic) params.diagnostic = "";
    url.search = new URLSearchParams(params).toString();
    await navigate(url.href);
    await wait("window.__e5?.started");
    await evaluate("__e5.releaseInit()");
    await wait("window.__e5.complete");
  }
  async function keyboard(chars) {
    const started = performance.now();
    for (const [index, key] of Array.from(chars).entries()) {
      await delay(Math.max(0, cadence * index - (performance.now() - started)));
      const code = `Key${key.toUpperCase()}`;
      const windowsVirtualKeyCode = key.toUpperCase().charCodeAt(0);
      await send("Input.dispatchKeyEvent", { type: "keyDown", key, code, text: key, unmodifiedText: key, windowsVirtualKeyCode });
      await send("Input.dispatchKeyEvent", { type: "keyUp", key, code, windowsVirtualKeyCode });
    }
  }
  async function typeInto({ group, target }, find, diagnostic) {
    const field = target === "note" ? noteEditor : group === "A" ? `${pane} .question-pane textarea` : questionEditor;
    if (find) {
      await runScenario(client, [{ key: "Meta+f" }, { wait: 'document.activeElement.matches(".popup-find-input")' },
        { type: target === "note" ? "Noteorbitsentinel" : "Questionorbitsentinel" }], wait);
      await wait('document.querySelectorAll("[data-popup-find]").length === 1');
    }
    if (target === "note" && !await evaluate(`!!${selector(field)}`)) await click(`${pane} [data-note-reply="n10"] [data-reply-primary]`);
    await click(field);
    await paint();
    await evaluate(`__e5.startTyping(${JSON.stringify(field)})`);
    await keyboard(typing);
    await paint();
    await evaluate("__e5.stopTyping()");
    const raw = await evaluate("__e5.report()");
    assert.equal(raw.typed, typing);
    assert.equal(raw.inputs.length, typing.length);
    assert.equal(raw.hits, find ? 1 : 0);
    if (diagnostic && find) {
      const rendered = target === "note" ? '[data-note-member="n10"]' : group === "A" ? ':not([data-note-member])' : '[data-note-member="q1"]';
      await evaluate("__e5.startDiagnostic()");
      await click(`${pane} .msg-tools${rendered} button[title="View source"]`);
      await wait('document.querySelectorAll("[data-popup-find]").length === 1');
      const afterSource = await evaluate("__e5.report()");
      await click(`${pane} .msg-tools${rendered} button[title="Rendered preview"]`);
      await wait('document.querySelectorAll("[data-popup-find]").length === 1');
      await evaluate("__e5.stopDiagnostic()");
      const afterRendered = await evaluate("__e5.report()");
      raw.afterSource = afterSource.diagnostic;
      raw.afterRendered = afterRendered.diagnostic;
    }
    return raw;
  }

  async function trial(dir, kind, sample, index, warmup) {
    const label = `${warmup ? "warmup" : "trial"}-${index}-${idOf(sample)}`;
    const beforeErrors = errors.length;
    await send("Tracing.start", { transferMode: "ReturnAsStream", categories: [
      "blink.user_timing", "devtools.timeline", "disabled-by-default-devtools.timeline.frame",
    ].join(",") });
    let raw;
    let trace;
    try {
      await open(sample, false);
      raw = kind === "startup" ? await evaluate("__e5.report()") : await typeInto(sample, kind === "find-on", false);
      // Keep the trace open until the surface has reached the compositor.
      await paint();
      const { data } = await send("Page.captureScreenshot", { format: "png", fromSurface: true });
      if (index === 1) await writeFile(join(dir, label + ".png"), Buffer.from(data, "base64"));
    } finally {
      trace = await stopTrace(client, join(dir, label + ".trace.json.gz"));
    }
    await write(join(dir, label + ".raw.json"), raw);
    const timing = traceTiming(trace, raw, kind);
    const frameGaps = raw.frames.slice(1).map((time, idx) => time - raw.frames[idx]);
    const longTasks = raw.tasks.filter(task => task.at < raw.typingEnd && task.at + task.duration > raw.typingStart);
    const result = { ...sample, label, index, warmup, timing, frameGaps, longTasks, raw };
    await write(join(dir, label + ".json"), result);
    assert.deepEqual(errors.slice(beforeErrors), []);
    return result;
  }

  const all = [];
  const kinds = ["startup", "find-off", "find-on"];
  for (const kind of kinds) {
    const order = kind === "startup" ? sampleOrder.filter(sample => !(sample.group === "C" && sample.target === "note")) : sampleOrder;
    for (let pass = 1; pass <= 2; pass++) {
      const dir = join(output, `${kind}-series-${pass}`);
      await mkdir(dir, { recursive: true });
      if (!await health(join(dir, "health-before.log"))) return;
      const measured = [];
      try {
        for (let index = probe ? 1 : -2; index <= (probe ? 1 : 15); index++) {
          // Rotate the cohorts. Alternate which C editor is typed first in a round.
          const rotation = kind === "startup" || index % 2 === 0 ? order : [...order.slice(0, 2), order[3], order[2]];
          for (const sample of rotation) {
            const result = await trial(dir, kind, sample, index, index < 1);
            if (index > 0) measured.push(result);
          }
          if (index > 0 && index % 5 === 0) process.stdout.write(`${kind} series ${pass} measured ${index}/15 rounds\n`);
        }
      } finally {
        await health(join(dir, "health-after.log"));
      }
      if (process.exitCode === 2) return;
      const rows = order.map(sample => summarize(idOf(sample), measured.filter(trial => idOf(trial) === idOf(sample)), kind));
      const gates = budget(rows, kind);
      console.log(`${kind} series ${pass}`);
      const print = table => console.table(table.map(row => Object.fromEntries(Object.entries(row)
        .map(([key, value]) => [key, typeof value === "number" ? precision(value) : value]))));
      print(rows);
      print(gates);
      const result = { kind, pass, rows, gates, directory: dir };
      await write(join(dir, "summary.json"), result);
      all.push(result);
      if (probe || !rows.some(row => row.largeSpread)) break;
    }
  }
  if (!probe) {
    const dir = join(output, "diagnostic");
    await mkdir(dir, { recursive: true });
    if (!await health(join(dir, "health-before.log"))) return;
    const diagnosis = [];
    try {
      for (const find of [false, true]) for (const sample of sampleOrder) {
        const beforeErrors = errors.length;
        await open(sample, true);
        const raw = await typeInto(sample, find, true);
        await write(join(dir, `${idOf(sample)}-${find ? "on" : "off"}.json`), raw);
        assert.deepEqual(errors.slice(beforeErrors), []);
        const { registrations, dispatches, geometry, marks } = raw.diagnostic;
        const windowKeys = dispatches.filter(event => ["keydown", "keyup"].includes(event.type) && !event.source.includes("requestPageInputExperiment"));
        diagnosis.push({ cohort: idOf(sample), find, characters: typing.length,
          keydownCallbacks: windowKeys.filter(event => event.type === "keydown").length,
          keyupCallbacks: windowKeys.filter(event => event.type === "keyup").length,
          consumed: windowKeys.filter(event => event.prevented).length,
          annotationDocumentListeners: registrations.filter(event => event.target === "document" && event.source.includes("AnnotationLayer")).length,
          geometryReads: sum(Object.values(geometry)), markMutations: marks.length,
          sourceToggleMarkMutations: find ? raw.afterRendered.marks.length - marks.length : 0 });
      }
    } finally {
      await health(join(dir, "health-after.log"));
    }
    console.log("Diagnostic counts (separate trials)");
    console.table(diagnosis);
    await write(join(dir, "summary.json"), diagnosis);
  }
  await write(join(output, "summary.json"), all);
  process.stdout.write(`E5 raw output: ${output}\n`);
  if (!probe && process.exitCode !== 2 && all.some(series => series.gates.some(gate => !gate.pass))) process.exitCode = 3;
}));
