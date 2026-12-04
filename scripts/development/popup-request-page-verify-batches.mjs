import assert from "node:assert/strict";
import { mkdir, writeFile } from "node:fs/promises";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { runScenario, withChrome, withVite } from "./popup-baseline-browser.mjs";

const root = fileURLToPath(new URL("../..", import.meta.url));
const output = process.env.POPUP_E4_OUT ?? "/tmp/rp-codex/p3-5-e4";
const pane = '.inbox-request:not([inert])';
const qField = `${pane} .question-pane[data-note-member="q1"] textarea`;
const bField = '[data-inbox-request="b"] textarea';
const reply = id => `${pane} [data-note-reply="${id}"]`;
const lastReply = '[data-inbox-request="n3"] textarea';
const sourceText = "Keep the rollout reversible.";
const noteText = "Compare the two rollback logs.";
const bText = "This selection belongs only to B.";
const lateText = "Do not include this late note.";
const image = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGOQm/AfAAJ9Aa5x8yHNAAAAAElFTkSuQmCC";
const answer = (userInput, selectedOptions = [], images = []) => ({ userInput, selectedOptions, images, files: [] });
const submit = (requestId, payload) => ["submit_popup", { requestId, submission: { answers: [payload] } }];
const ack = requestId => submit(requestId, answer("", ["Received"]));
const noteWire = submit("n2", answer(noteText, [], [{
  data: "data:image/png;base64," + image, mediaType: "image/png", filename: "rollback.png",
}]));
const qWire = submit("q1", answer(sourceText));
const cancelWire = ["cancel_popup", { requestId: "q1" }];
const errorN = "E4 note rejection";
const errorQ = "E4 question rejection";

await mkdir(output, { recursive: true });
await withVite(root, base => withChrome(async client => {
  const { evaluate, send, navigate, events } = client;
  const errors = [];
  const summary = [];
  const failures = [];
  events.addEventListener("Runtime.exceptionThrown", ({ detail }) => errors.push(detail.exceptionDetails.exception?.description ?? detail.exceptionDetails.text));
  events.addEventListener("Runtime.consoleAPICalled", ({ detail }) => {
    if (detail.type === "error" || detail.type === "warning") errors.push(detail.args.map(arg => arg.value ?? arg.description).join(" "));
  });
  await send("Runtime.enable");
  await send("Emulation.setDeviceMetricsOverride", { width: 900, height: 720, deviceScaleFactor: 1, mobile: false });
  const select = selector => `document.querySelector(${JSON.stringify(selector)})`;
  const exists = selector => `!!${select(selector)}`;
  const wait = condition => evaluate(`(async () => {
    const deadline = performance.now() + 4500;
    while (!(${condition})) {
      if (performance.now() >= deadline) throw new Error(${JSON.stringify("Timed out: " + condition)});
      await new Promise(requestAnimationFrame);
    }
  })()`);
  const drive = steps => runScenario(client, steps, wait);
  const click = selector => drive([{ click: selector }]);
  const type = (selector, text) => drive([{ click: selector }, { type: text }]);
  const snap = () => evaluate("__e4.snapshot()");
  const checkpoint = label => evaluate(`__e4.checkpoint(${JSON.stringify(label)})`);
  const action = (name, ...args) => evaluate(`__e4.${name}(...${JSON.stringify(args)})`);
  const shot = async name => {
    if (process.env.POPUP_SKIP_SCREENSHOTS === "1") return;
    const { data } = await send("Page.captureScreenshot", { format: "png", fromSurface: true });
    await writeFile(join(output, name + ".png"), Buffer.from(data, "base64"));
  };
  const frame = () => evaluate("new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve)))");
  const awaitCall = id => wait(`__e4.awaiting.includes(${JSON.stringify(id)})`);
  const settled = id => wait(`__e4.snapshot().visit === ${JSON.stringify(id)} && !__e4.snapshot().phase && !__e4.snapshot().answerPhase && !__e4.snapshot().dialog`);
  const idle = () => wait('__ng.calls.some(call => call.command === "popup_inbox_idle") && !__e4.snapshot().phase && !__e4.snapshot().dialog');
  const observeError = error => wait(`__e4.snapshot().errors.some(line => line.includes(${JSON.stringify(error)}))`);
  const busyDialog = () => wait(`${select(".page-cancel-dialog")}.getAttribute("aria-busy") === "true"`);
  const state = async (id, text) => assert.equal((await snap()).fields.find(entry => entry.card === id)?.value, text, id);
  const attachment = () => evaluate(`Array.from(document.querySelectorAll(${JSON.stringify(`${reply("n2")} .thumbs img, [data-inbox-request="n2"] .thumbs img`)}), el => el.getAttribute("src"))`);
  const stillNote = async () => {
    await state("n2", noteText);
    assert.deepEqual(await attachment(), ["data:image/png;base64," + image]);
  };

  async function start({ successor = false, reduced = false } = {}) {
    await send("Emulation.setEmulatedMedia", { features: [{ name: "prefers-reduced-motion", value: reduced ? "reduce" : "no-preference" }] });
    const url = new URL("prototype/popup-note-group-live.html", base);
    url.searchParams.set("batchExperiment", "");
    if (successor) url.searchParams.set("successor", "");
    await navigate(url.href);
    await wait(exists(qField));
    await action("observe");
    await type(qField, sourceText);
    await click(`${reply("n2")} [data-reply-primary]`);
    const noteInput = `${reply("n2")} textarea`;
    await type(noteInput, noteText);
    await evaluate(`(() => {
      const clipboardData = new DataTransfer();
      const bytes = Uint8Array.from(atob(${JSON.stringify(image)}), char => char.charCodeAt(0));
      clipboardData.items.add(new File([bytes], "rollback.png", { type: "image/png" }));
      ${select(noteInput)}.dispatchEvent(new ClipboardEvent("paste", { bubbles: true, cancelable: true, clipboardData }));
    })()`);
    await wait(exists(`${reply("n2")} .thumbs img`));
    await stillNote();
    await evaluate(`${select(noteInput)}.setSelectionRange(1, 4, "backward")`);
    await checkpoint("ready with both drafts and N2 attachment");
    return (await snap()).pane;
  }
  async function begin(mode) {
    if (mode === "send") {
      await click(`${pane} .footer > .btn-primary:last-child`);
    } else {
      await click(`${pane} [data-page-cancel-trigger]`);
      await wait(exists(".page-cancel-apply"));
      await checkpoint("fixed cancellation range");
    }
  }
  const apply = () => click(".page-cancel-apply");
  async function n1() {
    await awaitCall("n1");
    await action("resolve", "n1");
    await awaitCall("n2");
    await checkpoint("N1 invoke resolved before terminal, N2 held");
    await action("terminal", "n1");
  }
  async function n2() {
    await awaitCall("n2");
    await action("terminal", "n2");
    assert.deepEqual(await evaluate("__e4.awaiting"), ["n2"]);
    await checkpoint("N2 terminal arrived before its invoke reply");
    await action("resolve", "n2");
  }
  async function completeQ() {
    await awaitCall("q1");
    await action("resolve", "q1");
    await checkpoint("Q resolved with terminal held");
    assert.equal((await snap()).phase, null);
    await action("terminal", "q1");
  }
  async function addDelayedOlder(mode, duringConfirm = false) {
    await action("add", 3, 2);
    await wait(exists(`${pane} .ng-head[data-note-member=n3]`));
    await evaluate(`window.lateCard = ${select(`${pane} [data-find-seg="n3:message"]`)}`);
    if (mode === "send") {
      await click(`${reply("n3")} [data-reply-primary]`);
      await type(`${reply("n3")} textarea`, lateText);
      await evaluate(`window.lateEditor = ${select(`${reply("n3")} textarea`)}`);
    }
    if (duringConfirm) assert.match((await snap()).dialog, /2 notes/);
    await checkpoint(duringConfirm ? "N3 arrived with confirmation open" : "N3 arrived with N2 held");
  }

  async function run(name, mode, options, expected, body) {
    if (process.argv[2] && !name.includes(process.argv[2])) return;
    const beforeErrors = errors.length;
    let originalPane;
    let status = "passed";
    try {
      originalPane = await start(options);
      await begin(mode);
      await body(originalPane);
      await frame();
      await checkpoint("settled");
      const trace = await evaluate("__e4.trace");
      const invokes = trace.filter(entry => entry.action === "invoke");
      assert.deepEqual(invokes.map(({ command, args }) => [command, args]), expected);
      assert.ok(invokes.every(({ args }) => !Object.hasOwn(args, "wake")));
      const processed = trace.filter(entry => entry.action === "processed");
      assert.equal(new Set(processed.map(entry => entry.requestId)).size, processed.length);
      const last = await snap();
      const outgoing = last.receipt.animations.filter(entry => entry.name === "inbox-answer-out" && entry.completion === "out");
      const localQReceipt = trace.find(entry => entry.action === "terminal" && entry.requestId === "q1"
        && entry.winner === "popup" && entry.completion === "sent");
      // A remote completion also uses "waiting" during an unanimated handoff.
      const receipts = trace.filter(entry => entry.action === "completion-phase" && entry.phase === "waiting"
        && localQReceipt && entry.seq > localQReceipt.seq);
      assert.equal(receipts.length, options.receipt ? 1 : 0);
      if (options.receipt) {
        assert.ok(localQReceipt && receipts[0].seq > localQReceipt.seq);
        assert.equal(receipts[0].pane, originalPane);
      }
      assert.ok(outgoing.every(({ pane: key }) => key === originalPane), "B received an outgoing completion animation");
      assert.equal(outgoing.length > 0, !!(options.receipt && options.successor && !options.reduced));
      assert.deepEqual(await evaluate("__ng.unmocked"), []);
      assert.deepEqual(errors.slice(beforeErrors), []);
      summary.push({ scenario: name, calls: invokes.map(entry => entry.requestId).join(" → ") || "—",
        processed: processed.map(({ requestId, winner }) => `${requestId}:${winner}`).join(", ") || "—",
        receipt: receipts.length, shown: last.visit ?? "—", outcome: "PASS" });
    } catch (error) {
      status = "failed";
      await shot(`${name}-failure`);
      failures.push(error);
      console.error(name, error);
      summary.push({ scenario: name, outcome: "FAIL" });
    } finally {
      const data = await evaluate("window.__e4 ? JSON.parse(JSON.stringify({ trace: __e4.trace, state: __e4.snapshot(), ipc: __ng.calls })) : null");
      await writeFile(join(output, name + ".json"), JSON.stringify({ status, ...data, errors: errors.slice(beforeErrors) }, null, 2) + "\n");
    }
  }

  await run("send-phone-during-n2", "send", { successor: true }, [ack("n1"), noteWire], async () => {
    await n1();
    await action("terminal", "q1", "phone");
    await checkpoint("phone won while N2 stayed in flight");
    await n2();
    await settled("b");
  });
  await run("send-phone-during-q", "send", { successor: true }, [ack("n1"), noteWire, qWire], async () => {
    await n1(); await n2();
    await awaitCall("q1");
    await action("terminal", "q1", "phone");
    await action("resolve", "q1");
    await settled("b");
  });
  await run("send-delayed-older-n3", "send", {}, [ack("n1"), noteWire, qWire], async originalPane => {
    await n1(); await addDelayedOlder("send"); await n2(); await completeQ();
    await settled("n3");
    assert.equal((await snap()).pane, originalPane);
    assert.equal(await evaluate(`${select(`${pane} [data-find-seg="message"]`)} === lateCard`), true);
    assert.equal(await evaluate(`${select(lastReply)} === lateEditor`), true);
    await state("n3", lateText);
    await shot("send-delayed-older-n3");
  });
  await run("send-newer-n3", "send", {}, [ack("n1"), noteWire, qWire], async originalPane => {
    await n1();
    await action("add", 3, 4);
    await wait(exists('[data-inbox-row="n3"]'));
    assert.deepEqual((await snap()).visibleCards, ["n1", "n2", "q1"]);
    await click('[data-inbox-row="n3"]');
    await settled("n3");
    await type(lastReply, lateText);
    const latePane = (await snap()).pane;
    assert.notEqual(latePane, originalPane);
    await evaluate(`window.lateEditor = ${select(lastReply)}; lateEditor.setSelectionRange(1, 4, "backward")`);
    await n2(); await completeQ(); await settled("n3");
    assert.equal((await snap()).pane, latePane);
    assert.equal(await evaluate("document.activeElement === lateEditor"), true);
    assert.deepEqual((await snap()).focused, { value: lateText, selection: [1, 4, "backward"] });
  });
  await run("send-n2-rejected", "send", {}, [ack("n1"), noteWire], async () => {
    await n1(); await action("resolve", "n2", errorN);
    await observeError(errorN);
    await settled("q1");
    await stillNote();
    await state("q1", sourceText);
    await shot("send-n2-rejected");
  });
  await run("send-q-rejected", "send", {}, [ack("n1"), noteWire, qWire], async () => {
    await n1(); await n2(); await awaitCall("q1");
    await action("resolve", "q1", errorQ);
    await observeError(errorQ);
    await settled("q1");
    await state("q1", sourceText);
    await shot("send-q-rejected");
  });
  await run("send-switch-b", "send", { successor: true }, [ack("n1"), noteWire, qWire], async () => {
    await n1();
    await click('[data-inbox-row="b"]');
    await settled("b");
    await type(bField, bText);
    const bPane = (await snap()).pane;
    await evaluate(`window.bEditor = ${select(bField)}; bEditor.setSelectionRange(1, 4, "backward")`);
    await checkpoint("B visit owns its own selection");
    await n2(); await completeQ(); await settled("b");
    const last = await snap();
    assert.equal(last.pane, bPane);
    assert.deepEqual(last.focused, { value: bText, selection: [1, 4, "backward"] });
    assert.equal(await evaluate("document.activeElement === bEditor"), true);
  });
  for (const [label, successor, reduced] of [["last", false, false], ["successor", true, false], ["successor-reduced", true, true]]) {
    await run(`send-success-${label}`, "send", { successor, reduced, receipt: true }, [ack("n1"), noteWire, qWire], async () => {
      await n1(); await n2(); await completeQ();
      await (successor ? settled("b") : idle());
    });
  }

  await run("cancel-phone-before-approval", "cancel", {}, [], async () => {
    await action("terminal", "q1", "phone");
    await settled("n1");
    await stillNote();
  });
  await run("cancel-phone-during-n2", "cancel", { successor: true }, [ack("n1"), ack("n2")], async () => {
    await apply(); await n1(); await busyDialog();
    await action("terminal", "q1", "phone");
    await n2(); await settled("b");
  });
  for (const duringConfirm of [true, false]) {
    await run(`cancel-delayed-older-n3-${duringConfirm ? "confirm" : "n2"}`, "cancel", {}, [ack("n1"), ack("n2"), cancelWire], async originalPane => {
      if (duringConfirm) await addDelayedOlder("cancel", true);
      await apply(); await n1();
      if (!duringConfirm) await addDelayedOlder("cancel");
      await n2();
      assert.deepEqual((await snap()).visibleCards, ["n1", "n2", "n3", "q1"]);
      await completeQ(); await settled("n3");
      assert.equal((await snap()).pane, originalPane);
      assert.deepEqual((await snap()).rows, ["n3"]);
      assert.equal(await evaluate(`${select(`${pane} [data-find-seg="message"]`)} === lateCard`), true);
    });
  }
  await run("cancel-n2-rejected-retry", "cancel", {}, [ack("n1"), ack("n2"), cancelWire, ack("n2")], async () => {
    await apply(); await n1();
    await action("resolve", "n2", errorN);
    await completeQ();
    await observeError(errorN);
    await stillNote();
    await shot("cancel-n2-rejected");
    await apply();
    await awaitCall("n2");
    await action("resolve", "n2"); await action("terminal", "n2");
    await idle();
  });
  await run("cancel-q-rejected-keep", "cancel", {}, [ack("n1"), ack("n2"), cancelWire], async () => {
    await apply(); await n1(); await n2();
    await awaitCall("q1"); await action("resolve", "q1", errorQ);
    await observeError(errorQ);
    await state("q1", sourceText);
    await click(".page-cancel-keep");
    await settled("q1");
    await state("q1", sourceText);
    assert.deepEqual((await snap()).errors, []);
  });
  await run("cancel-switch-b", "cancel", { successor: true }, [ack("n1"), ack("n2"), cancelWire], async () => {
    await apply(); await n1();
    await action("focus", "b");
    assert.equal((await snap()).visit, "q1");
    await n2(); await completeQ();
    await settled("b");
    await state("b", "");
    assert.notDeepEqual((await snap()).focused?.selection, [1, 4, "backward"]);
  });
  for (const [label, successor, reduced] of [["last", false, false], ["successor", true, false], ["successor-reduced", true, true]]) {
    await run(`cancel-success-${label}`, "cancel", { successor, reduced }, [ack("n1"), ack("n2"), cancelWire], async () => {
      await apply(); await n1(); await n2();
      assert.deepEqual((await snap()).visibleCards, ["n1", "n2", "q1"]);
      await completeQ();
      await (successor ? settled("b") : idle());
    });
  }
  assert.ok(summary.length, "No matching E4 scenario");
  console.table(summary);
  await writeFile(join(output, "summary.json"), JSON.stringify(summary, null, 2) + "\n");
  process.stdout.write(`E4 raw output: ${output}\n`);
  if (failures.length) process.exitCode = 1;
}));
