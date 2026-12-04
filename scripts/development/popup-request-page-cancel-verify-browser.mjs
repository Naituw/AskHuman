import assert from "node:assert/strict";
import { mkdir, writeFile } from "node:fs/promises";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { runScenario, withChrome, withVite } from "./popup-baseline-browser.mjs";

const root = fileURLToPath(new URL("../..", import.meta.url));
const output = "/tmp/rp-codex/p3-3-shots";
const filter = process.argv[2];
const pane = '.inbox-request:not([inert])';
const trigger = `${pane} [data-page-cancel-trigger]`;
const dialog = ".page-cancel-dialog";
const noteField = `${pane} [data-note-reply="n2"] textarea`;
const questionField = `${pane} .question-pane[data-note-member="q1"] textarea`;
const editors = `${pane} .an-editor textarea`;
const calls = `__ng.calls.filter(({command}) => command === "submit_popup" || command === "cancel_popup")`;

await withVite(root, base => withChrome(async client => {
  const { send, evaluate, navigate, events } = client;
  const errors = [];
  events.addEventListener("Runtime.exceptionThrown", ({ detail }) => errors.push(detail.exceptionDetails.exception?.description ?? detail.exceptionDetails.text));
  events.addEventListener("Runtime.consoleAPICalled", ({ detail }) => {
    if (detail.type === "error" || detail.type === "warning") errors.push(detail.args.map(arg => arg.value ?? arg.description).join(" "));
  });
  await send("Runtime.enable");
  await send("Emulation.setDeviceMetricsOverride", { width: 900, height: 720, deviceScaleFactor: 1, mobile: false });
  await send("Emulation.setEmulatedMedia", { features: [{ name: "prefers-reduced-motion", value: "reduce" }] });

  const exists = selector => `!!document.querySelector(${JSON.stringify(selector)})`;
  const wait = condition => evaluate(`(async () => {
    const end = performance.now() + 5000;
    while (performance.now() < end) {
      if (${condition}) return;
      await new Promise(resolve => setTimeout(resolve, 16));
    }
    throw new Error(${JSON.stringify(`Timed out waiting for ${condition}`)});
  })()`);
  const run = steps => runScenario(client, steps, wait);
  const click = selector => run([{ click: selector }]);
  const key = async (value, shift = false) => {
    const options = { key: value, code: value, windowsVirtualKeyCode: value === "Tab" ? 9 : 13, modifiers: shift ? 8 : 0 };
    await send("Input.dispatchKeyEvent", { ...options, type: "keyDown", ...(value === "Enter" ? { text: "\r" } : {}) });
    await send("Input.dispatchKeyEvent", { ...options, type: "keyUp" });
  };
  const type = value => run([{ type: value }]);
  const field = selector => `document.querySelector(${JSON.stringify(selector)})`;
  const checkFocus = selector => evaluate(`document.activeElement === ${field(selector)}`);
  const start = async (lang = "en", theme = "light", multi = false) => {
    const url = new URL("prototype/popup-note-group-live.html", base);
    url.search = new URLSearchParams({ cancelCheck: "", lang, theme }).toString();
    if (multi) url.searchParams.set("multi", "");
    await navigate(url.href);
    await wait(`${exists(trigger)} && !${field(trigger)}.disabled`);
  };
  const draft = async () => {
    await click(questionField);
    await type("Keep the rollback available.");
    if (!await evaluate(exists(noteField))) await click(`${pane} [data-note-reply="n2"] [data-reply-primary]`);
    await wait(exists(noteField));
    await click(noteField);
    await type("Check the paired build again.");
  };
  const shot = async name => {
    if (process.env.POPUP_SKIP_SCREENSHOTS === "1") return;
    await mkdir(output, { recursive: true });
    const { data } = await send("Page.captureScreenshot", { format: "png", fromSurface: true });
    await writeFile(join(output, `${name}.png`), Buffer.from(data, "base64"));
  };
  const selectText = async () => {
    const { x, y } = await evaluate(`(() => {
      const paragraph = ${field(`${pane} [data-annotation-root][data-note-member="q1"] p`)};
      paragraph.scrollIntoView({ block: "center" });
      const text = paragraph.firstChild;
      const range = document.createRange();
      range.setStart(text, 0);
      range.setEnd(text, 20);
      const rect = range.getBoundingClientRect();
      return { x: rect.left + 12, y: rect.top + rect.height / 2 };
    })()`);
    assert.ok(await evaluate(`!!document.elementFromPoint(${x}, ${y})?.closest('[data-annotation-root][data-note-member="q1"]')`), `The selected word is obscured at ${x}, ${y}`);
    for (const clickCount of [1, 2]) {
      await send("Input.dispatchMouseEvent", { type: "mousePressed", x, y, button: "left", buttons: 1, clickCount });
      await send("Input.dispatchMouseEvent", { type: "mouseReleased", x, y, button: "left", buttons: 0, clickCount });
    }
    assert.ok(await evaluate("window.getSelection().toString()"), "Double-clicking the question did not select its text");
    await wait(exists(`${pane} .an-fab`));
    await click(`${pane} .an-fab`);
    await wait(exists(editors));
  };

  if (!filter || filter === "editor") {
    await start();
    await selectText();
    await type("Annotation in progress");
    await evaluate(`window.editorBeforeCancel = ${field(editors)}; editorBeforeCancel.setSelectionRange(2, 8, "backward")`);
    await click(trigger);
    await wait(exists(`${dialog} [data-discard="annotations"]`));
    assert.equal(await checkFocus(`${dialog} .page-cancel-keep`), true);
    await key("Tab");
    assert.equal(await checkFocus(`${dialog} .page-cancel-apply`), true);
    await key("Tab", true);
    await click(`${dialog} .page-cancel-keep`);
    await wait(`!${exists(dialog)}`);
    assert.deepEqual(await evaluate(calls), []);
    assert.equal(await evaluate(`document.activeElement === editorBeforeCancel`), true, "Opening Cancel by mouse lost the annotation editor's focus on Keep");
    assert.deepEqual(await evaluate(`[editorBeforeCancel.selectionStart, editorBeforeCancel.selectionEnd, editorBeforeCancel.selectionDirection]`), [2, 8, "backward"]);
    await type("edited");
    assert.equal(await evaluate(`editorBeforeCancel.value`), "Aneditedon in progress");
    assert.equal(await evaluate(`document.querySelectorAll("mark[data-annotation-id]").length`), 0);
    await click(`${pane} .an-editor .btn-primary`);
    assert.equal(await evaluate(`document.querySelectorAll("mark[data-annotation-id]").length`), 1);
    process.stdout.write(`${JSON.stringify({ scenario: "keep an unsaved annotation", terminalIpc: 0, selection: [2, 8, "backward"] })}\n`);
  }

  if (!filter || filter === "reply") {
    await start();
    await draft();
    await evaluate(`${field(trigger)}.click()`);
    await wait(exists(`${dialog} .page-cancel-keep`));
    assert.equal(await evaluate(`${field(`${pane} [data-note-reply="n2"]`)}.dataset.replyState`), "typing", "Opening the cover folded the focused note reply");
    await click(`${dialog} .page-cancel-keep`);
    assert.equal(await checkFocus(noteField), true);
    assert.deepEqual(await evaluate(calls), []);
    process.stdout.write(`${JSON.stringify({ scenario: "keep an open note reply", terminalIpc: 0 })}\n`);
  }

  if (!filter || filter === "multi") {
    await start("en", "light", true);
    const firstAnswer = `${pane} [data-note-member="q1"][data-q-index="0"] textarea`;
    await click(firstAnswer);
    await type("Retain this answer.");
    await evaluate(`${field(firstAnswer)}.setSelectionRange(2, 8, "backward")`);
    await click(trigger);
    await wait(exists(`${dialog} [data-discard="answers"]`));
    await click(`${dialog} .page-cancel-keep`);
    assert.equal(await checkFocus(firstAnswer), true, "Multi-question Cancel lost the focused answer on Keep");
    assert.deepEqual(await evaluate(`(() => { const field = ${field(firstAnswer)}; return [field.selectionStart, field.selectionEnd, field.selectionDirection]; })()`), [2, 8, "backward"]);
    assert.deepEqual(await evaluate(calls), []);
    process.stdout.write(`${JSON.stringify({ scenario: "keep the multi-question composer's focus", terminalIpc: 0 })}\n`);
  }

  if (!filter || filter === "failure-layout") {
    await start();
    await click(trigger);
    await wait(`${calls}.length === 1`);
    const reason = "Unavailable".repeat(60);
    for (const [index, id] of ["n1", "n2", "q1"].entries()) {
      await evaluate(`__ng.settle(${JSON.stringify(id)}, ${JSON.stringify(reason)})`);
      await wait(index < 2 ? `${calls}.length === ${index + 2}` : exists(`${dialog} [data-cancel-failure="q1"]`));
    }
    const layout = await evaluate(`(() => {
      const list = ${field(`${dialog} .page-cancel-failures`)};
      const reason = ${field(`${dialog} .page-cancel-failure-reason`)};
      list.scrollTop = list.scrollHeight;
      return { wraps: reason.scrollWidth === reason.clientWidth, scrolls: list.scrollTop > 0 && getComputedStyle(list).overflowY === "auto" };
    })()`);
    assert.deepEqual(layout, { wraps: true, scrolls: true });
    process.stdout.write(`${JSON.stringify({ scenario: "long failure reasons wrap and the list scrolls", ...layout })}\n`);
  }

  if (!filter) for (const lang of ["en", "zh"]) for (const theme of ["light", "dark"]) {
    await start(lang, theme);
    await draft();
    await evaluate(`window.contentBeforeCancel = ${field(`${pane} .content`)}`);
    await click(trigger);
    await wait(exists(`${dialog} [data-discard="noteReplies"]`));
    assert.equal(await evaluate(`${field("#page-cancel-title")}.textContent`), lang === "zh" ? "取消这一页？" : "Cancel this page?");
    assert.equal(await evaluate(`document.querySelectorAll(${JSON.stringify(`${pane} .ng-head[data-note-member^="n"]`)}).length`), 2);
    await evaluate("__ng.add(3,4)");
    await wait(exists('[data-inbox-row="n3"]'));
    assert.equal(await evaluate(exists(`${pane} .ng-head[data-note-member="n3"]`)), false);
    await click(`${dialog} .page-cancel-apply`);
    await wait(`${calls}.length === 1`);
    const working = lang === "zh" ? "正在取消这一页…" : "Canceling this page…";
    assert.equal(await evaluate(`${field(dialog)}.innerText.trim()`), working);
    assert.equal(await checkFocus(dialog), true);
    if ((lang === "en" && theme === "dark") || (lang === "zh" && theme === "light")) await shot(`executing-${lang}-${theme}`);
    await evaluate(`__ng.settle("n1")`);
    await wait(`${calls}.length === 2`);
    await evaluate(`__ng.terminal("n1")`);
    await evaluate(`__ng.settle("n2", ${JSON.stringify(lang === "zh" ? "留言助手暂不可用" : "The note handler is temporarily unavailable")})`);
    await wait(`${calls}.length === 3`);
    await evaluate(`__ng.terminal("q1")`);
    assert.equal(await evaluate(`document.querySelectorAll(${JSON.stringify(`${pane} .ng-head[data-note-member^="n"]`)}).length`), 2);
    await evaluate(`__ng.settle("q1")`);
    await wait(exists(`${pane} [data-cancel-error="n2"]`));
    const receipt = lang === "zh" ? "已收到" : "Received";
    const ack = requestId => ({ command: "submit_popup", args: { requestId, submission: { answers: [
      { selectedOptions: [receipt], userInput: "", images: [], files: [] },
    ] } } });
    const received = await evaluate(calls);
    assert.deepEqual(received, [ack("n1"), ack("n2"), { command: "cancel_popup", args: { requestId: "q1" } }]);
    assert.equal(await evaluate(`${field(`${pane} .content`)} === contentBeforeCancel`), true);
    assert.equal(await evaluate(exists(`${pane} .ng-head[data-note-member="n3"]`)), true);
    assert.equal(await evaluate(exists(questionField)), false);
    const failureReason = `${dialog} [data-cancel-failure="n2"] .page-cancel-failure-reason`;
    assert.equal(await evaluate(`${field(failureReason)}.textContent.trim()`), await evaluate(`${field(`${pane} [data-cancel-error="n2"]`)}.textContent.trim()`));
    const contrast = await evaluate(`(() => {
      const reason = ${field(failureReason)};
      const bounds = reason.getBoundingClientRect();
      if (document.elementFromPoint(bounds.left + 4, bounds.top + 5) !== reason) return 0;
      const ctx = document.createElement("canvas").getContext("2d", { willReadFrequently: true });
      function luminance(color) {
        ctx.fillStyle = color;
        ctx.fillRect(0, 0, 1, 1);
        const channels = Array.from(ctx.getImageData(0, 0, 1, 1).data).slice(0, 3).map(value => {
          const srgb = value / 255;
          return srgb <= 0.04045 ? srgb / 12.92 : ((srgb + 0.055) / 1.055) ** 2.4;
        });
        return channels[0] * 0.2126 + channels[1] * 0.7152 + channels[2] * 0.0722;
      }
      const values = [luminance(getComputedStyle(reason).color), luminance(getComputedStyle(${field(dialog)}).backgroundColor)];
      return (Math.max(...values) + 0.05) / (Math.min(...values) + 0.05);
    })()`);
    assert.ok(contrast >= 4.5, `Failure reason is obscured or below 4.5:1 contrast (${contrast.toFixed(2)})`);
    await shot(`failure-${lang}-${theme}`);
    await click(`${dialog} .page-cancel-apply`);
    await wait(`${calls}.length === 4`);
    assert.deepEqual(await evaluate(`${calls}.slice(3)`), [ack("n2")]);
    await evaluate(`__ng.settle("n2"); __ng.terminal("n2")`);
    await wait(`${field(pane)}?.dataset.inboxRequest === "n3" && !${exists(dialog)}`);
    process.stdout.write(`${JSON.stringify({ scenario: "frozen confirmation and failed-item retry", lang, theme, calls: received, survivor: "n3", contrast: Number(contrast.toFixed(2)) })}\n`);
  }
  assert.deepEqual(errors, []);
}));
