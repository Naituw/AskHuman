import assert from "node:assert/strict";
import { mkdir, writeFile } from "node:fs/promises";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { runScenario, withChrome, withVite } from "./popup-baseline-browser.mjs";
import { verifyFooterGeometry } from "./popup-request-page-footer-geometry.mjs";

const root = fileURLToPath(new URL("../..", import.meta.url));
const output = "/tmp/rp-codex/p3-4-shots";
const filter = process.argv[2];
const pane = ".inbox-request:not([inert])";
const footer = `${pane} .footer`;
const sendButton = `${footer} > button:last-child`;
const quickReplyButton = `${footer} .qr-trigger:not(.an-chip)`;
const quickReplyMenu = `${footer} .qr-anchor:not(.an-anchor) .qr-menu`;
const note = `${pane} [data-note-reply="n2"]`;
const question = `${pane} [data-note-member="q1"]`;
const field = selector => `document.querySelector(${JSON.stringify(selector)})`;
const exists = selector => `!!${field(selector)}`;
const calls = `__ng.calls.filter(({command}) => command === "submit_popup" || command === "cancel_popup")`;
const log = message => process.stdout.write(`${JSON.stringify(message)}\n`);

await withVite(root, base => withChrome(async client => {
  const { send, evaluate, navigate, events } = client;
  const errors = [];
  events.addEventListener("Runtime.exceptionThrown", ({ detail }) => errors.push(detail.exceptionDetails.exception?.description ?? detail.exceptionDetails.text));
  events.addEventListener("Runtime.consoleAPICalled", ({ detail }) => {
    if (detail.type === "warning" || detail.type === "error") errors.push(detail.args.map(arg => arg.value ?? arg.description).join(" "));
  });
  await send("Runtime.enable");
  await send("Emulation.setEmulatedMedia", { features: [{ name: "prefers-reduced-motion", value: "reduce" }] });
  const wait = condition => evaluate(`(async () => {
    const deadline = performance.now() + 5000;
    while (performance.now() < deadline) {
      if (${condition}) return;
      await new Promise(requestAnimationFrame);
    }
    throw new Error(${JSON.stringify(`Timed out: ${condition}`)});
  })()`);
  const paint = () => evaluate("new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve)))");
  const run = steps => runScenario(client, steps, wait);
  const click = selector => run([{ click: selector }]);
  const start = async (options = {}, width = 900) => {
    await send("Emulation.setDeviceMetricsOverride", { width, height: 720, deviceScaleFactor: 1, mobile: false });
    const url = new URL("prototype/popup-note-group-live.html", base);
    url.search = new URLSearchParams({ footerCheck: "", lang: "en", theme: "light", ...options }).toString();
    await navigate(url.href);
    await wait(`${exists(footer)} && __ng.calls.some(call => call.command === "popup_inbox_finish")`);
    await paint();
  };
  const shot = async name => {
    await paint();
    await mkdir(output, { recursive: true });
    const { data } = await send("Page.captureScreenshot", { format: "png", fromSurface: true });
    await writeFile(join(output, `4b-${name}.png`), Buffer.from(data, "base64"));
  };
  const primaryKey = async (key, code, windowsVirtualKeyCode) => {
    const modifiers = await evaluate("navigator.userAgent.toLowerCase().includes('mac')") ? 4 : 2;
    const press = { key, code, windowsVirtualKeyCode, modifiers };
    await send("Input.dispatchKeyEvent", { ...press, type: "rawKeyDown" });
    await send("Input.dispatchKeyEvent", { ...press, type: "keyUp" });
  };
  const submitKey = () => primaryKey("Enter", "Enter", 13);
  const quickReplyKey = () => primaryKey("k", "KeyK", 75);
  const badgeOwners = () => evaluate(`Array.from(document.querySelectorAll(".inbox-request:not([inert]) button kbd"))
    .filter(kbd => /↵|Ctrl\\+Enter/.test(kbd.textContent) && kbd.getClientRects().length)
    .map(kbd => kbd.parentElement.textContent.replace(kbd.textContent, "").trim())`);
  const themes = ["light", "dark"];
  const langs = ["zh", "en"];

  if (!filter || filter === "slow") {
    for (const lang of langs) for (const theme of themes) {
      await start({ lang, theme, slow: "" });
      await evaluate("__ng.addQuestion(1)");
      await wait(exists(`${pane} .question-status.status-loading`));
      assert.deepEqual(await evaluate(`Array.from(${field(footer)}.querySelectorAll("button")).map(button => [button.textContent.trim(), button.disabled, !!button.querySelector("kbd")])`),
        [[lang === "en" ? "Send" : "发送", true, false]]);
      await evaluate(`${field(sendButton)}.click()`);
      await submitKey();
      assert.deepEqual(await evaluate(calls), []);
      await shot(`slow-${lang}-${theme}-900`);
      if (lang === "en" && theme === "light") {
        const edge = () => evaluate(`(() => { const { right, bottom } = ${field(sendButton)}.getBoundingClientRect(); return { right, bottom }; })()`);
        const before = await edge();
        await evaluate("__ng.settleInit()");
        await wait(exists(`${footer} .btn-later`));
        const after = await edge();
        for (const axis of ["right", "bottom"]) assert.ok(Math.abs(before[axis] - after[axis]) <= 0.5, JSON.stringify({ before, after }));
        await shot("slow-ready-en-light-900");
        log({ scenario: "slow to ready", before, after, terminalIpc: 0 });
      }
    }
    await start({ slow: "", theme: "dark" });
    await evaluate("__ng.addQuestion(1)");
    await wait(exists(`${pane} .question-status.status-loading`));
    await evaluate("__ng.settleInit('question form unavailable')");
    await wait(exists(`${pane} .question-status.status-error`));
    assert.equal(await evaluate(`${field(sendButton)}.disabled`), true);
    assert.match(errors.pop(), /popup_init.*question form unavailable/s);
    await shot("slow-failed-en-dark-900");
    await start({ slow: "" }, 420);
    await evaluate("__ng.addQuestion(1)");
    await wait(exists(`${pane} .question-status.status-loading`));
    assert.ok(await evaluate(`${field(sendButton)}.getBoundingClientRect().right <= innerWidth`));
    await shot("slow-en-light-420");
  }

  if (!filter || filter === "editing") for (const lang of langs) for (const theme of themes) {
    await start({ lang, theme });
    await click(`${question} .option`);
    await click(`${note} [data-reply-primary]`);
    await wait(exists(`${note} textarea`));
    assert.deepEqual(await badgeOwners(), [lang === "en" ? "Send" : "发送"]);
    await shot(`empty-reply-${lang}-${theme}-900`);
    await run([{ type: lang === "en" ? "Which commit removed retries?" : "是哪个提交移除了重试？" }]);
    assert.deepEqual(await badgeOwners(), [lang === "en" ? "Done" : "完成"]);
    await shot(`reply-owns-key-${lang}-${theme}-900`);
    await submitKey();
    await wait(exists(`${note} .ng-bubble-text`));
    assert.deepEqual(await evaluate(calls), []);
    assert.deepEqual(await badgeOwners(), [lang === "en" ? "Send" : "发送"]);
    log({ scenario: "reply key handoff", lang, theme, terminalIpc: 0 });
  }

  if (!filter || filter === "sending") for (const [lang, theme] of [["zh", "light"], ["en", "dark"]]) {
    await start({ lang, theme });
    await click(`${question} .option`);
    await click(sendButton);
    await wait(`${calls}.length === 1`);
    assert.deepEqual(await evaluate(calls), [
      { command: "submit_popup", args: { requestId: "n1", submission: { answers: [{ selectedOptions: ["已收到"], userInput: "", images: [], files: [] }] } } },
    ]);
    assert.equal(await evaluate(`${field(sendButton)}.textContent.trim()`), lang === "en" ? "Sending…" : "发送中…");
    assert.equal(await evaluate(`${field(`${footer} .btn-later`)}.disabled`), true);
    assert.equal(await evaluate(`${field(quickReplyButton)}.disabled`), true);
    await quickReplyKey();
    await paint();
    assert.equal(await evaluate(exists(quickReplyMenu)), false);
    assert.deepEqual(await badgeOwners(), []);
    await shot(`sending-${lang}-${theme}-900`);
    await evaluate("__ng.settleSubmit('note delivery refused')");
    await wait(`!${field(`${footer} .btn-later`)}.disabled`);
    assert.equal(await evaluate(`${field(quickReplyButton)}.disabled`), false);
    await quickReplyKey();
    await wait(exists(quickReplyMenu));
    assert.equal(await evaluate(`${calls}.length`), 1);
    log({ scenario: "sending and quick reply lock follow N1 and clear after failure", lang, theme, terminalIpc: 1 });
  }

  if (!filter || filter === "multi") for (const flow of ["vertical", "sequential"]) {
    await start({ flow });
    const first = flow === "vertical" ? `${question}.q-card[data-q-index="0"]` : `${question}.question-pane`;
    await click(`${first} .option`);
    await wait(`document.querySelector(".inbox-request:not([inert]) .footer button kbd")`);
    assert.deepEqual(await badgeOwners(), ["Next"]);
    await shot(`${flow}-next-en-light-900`);
    await submitKey();
    const last = flow === "vertical" ? `${question}.q-card[data-q-index="1"] textarea` : `${question}.question-pane textarea`;
    await wait(`${exists(last)} && ${field(last)} === document.activeElement`);
    assert.deepEqual(await evaluate(calls), []);
    assert.deepEqual(await badgeOwners(), ["Submit"]);
    await shot(`${flow}-submit-en-light-900`);
    log({ scenario: "multi-question key moves from Next to Submit", flow });
  }

  const annotate = async (id, text) => {
    const owner = `${pane} [data-note-member="${id}"]`;
    const body = `${owner}[data-annotation-root] p, ${owner} [data-annotation-root] p`;
    const { x, y } = await evaluate(`(() => {
      const paragraph = ${field(body)};
      paragraph.scrollIntoView({ block: "center" });
      const range = document.createRange();
      range.selectNodeContents(paragraph.firstChild);
      const rect = range.getBoundingClientRect();
      return { x: rect.left + 10, y: rect.top + rect.height / 2 };
    })()`);
    assert.ok(await evaluate(`document.elementFromPoint(${x}, ${y}).closest("[data-annotation-root]")`), `Could not see the annotation text for ${id}`);
    for (const clickCount of [1, 2]) {
      await send("Input.dispatchMouseEvent", { type: "mousePressed", x, y, button: "left", buttons: 1, clickCount });
      await send("Input.dispatchMouseEvent", { type: "mouseReleased", x, y, button: "left", buttons: 0, clickCount });
    }
    await wait(exists(`${pane} .an-fab`));
    await click(`${pane} .an-fab`);
    await wait(exists(`${pane} .an-editor textarea`));
    await run([{ type: text }]);
    await click(`${pane} .an-editor .btn-primary`);
    await wait(`!${exists(`${pane} .an-editor`)}`);
  };
  if (!filter || filter === "annotations") {
    const variants = langs.flatMap(lang => themes.map(theme => ({ lang, theme })));
    variants.push({ lang: "en", theme: "light", noMessage: "" });
    for (const options of variants) {
      await start(options);
      await annotate("n1", options.lang === "zh" ? "这里补一下超时上限。" : "Mention the timeout ceiling here.");
      await annotate("q1", options.lang === "zh" ? "也要覆盖并发重试。" : "Cover concurrent retries as well.");
      const chip = `${footer} .an-chip`;
      assert.equal(await evaluate(`${field(`${chip} .an-count`)}.textContent`), "2");
      await click(chip);
      assert.deepEqual(await evaluate(`Array.from(document.querySelectorAll(".an-list [data-annotation-card]"), card => card.dataset.annotationCard)`), ["n1", "q1"]);
      assert.deepEqual(await evaluate(`Array.from(document.querySelectorAll(".an-list .an-num"), num => num.textContent)`), ["1", "1"]);
      if ("noMessage" in options) assert.equal(await evaluate(`${field('[data-annotation-card="q1"] .an-card-excerpt')}.textContent`), "Add the idempotency key now?");
      await shot(`annotations${"noMessage" in options ? "-no-message" : ""}-${options.lang}-${options.theme}-900`);
    }
    await start({}, 420);
    await annotate("n1", "Mention the timeout ceiling here.");
    const chip = `${footer} .an-chip`;
    assert.equal(await evaluate(`${field(`${chip} .an-count`)}.textContent`), "1");
    assert.ok(await evaluate(`${field(chip)}.getBoundingClientRect().right <= innerWidth`));
    await shot("annotations-en-light-420");
    log({ scenario: "two real annotations, per-card numbering", captures: 6 });
  }
  if (!filter || filter === "geometry" || filter.startsWith("geometry-")) {
    await verifyFooterGeometry({ client, base, wait, paint, click, run, filter });
  }
  assert.deepEqual(errors, []);
}));
