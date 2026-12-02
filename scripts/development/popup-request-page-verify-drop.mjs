import assert from "node:assert/strict";
import { mkdir, writeFile } from "node:fs/promises";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { runScenario, withChrome, withVite } from "./popup-baseline-browser.mjs";

const root = fileURLToPath(new URL("../..", import.meta.url));
const output = "/tmp/rp-codex/p3-4c2-shots";
const pane = ".inbox-request:not([inert])";
const note = pane + ' [data-note-reply="n1"]';
const editor = note + " textarea";
const third = pane + ' .q-card[data-note-member="q1"][data-q-index="2"]';
const field = selector => `document.querySelector(${JSON.stringify(selector)})`;
const selected = process.argv[2];
const paths = ["/tmp/verification-report.pdf"];

await withVite(root, base => withChrome(async client => {
  const { evaluate, send, navigate, events } = client;
  const errors = [];
  events.addEventListener("Runtime.exceptionThrown", ({ detail }) => errors.push(detail.exceptionDetails.exception?.description ?? detail.exceptionDetails.text));
  events.addEventListener("Runtime.consoleAPICalled", ({ detail }) => {
    if (["warning", "error"].includes(detail.type)) errors.push(detail.args.map(arg => arg.value ?? arg.description).join(" "));
  });
  await send("Runtime.enable");
  await send("Emulation.setDeviceMetricsOverride", { width: 900, height: 720, deviceScaleFactor: 1, mobile: false });
  await send("Emulation.setEmulatedMedia", { features: [{ name: "prefers-reduced-motion", value: "reduce" }] });
  const wait = condition => evaluate(`(async () => {
    const deadline = performance.now() + 5000;
    while (performance.now() < deadline) {
      if (${condition}) return;
      await new Promise(requestAnimationFrame);
    }
    throw new Error(${JSON.stringify("Timed out: " + condition)});
  })()`);
  async function prepare(strict, lang, theme) {
    const url = new URL("prototype/popup-note-group-live.html", base);
    url.search = new URLSearchParams({ dropCheck: "", lang, theme, ...(strict ? { strict: "" } : {}) }).toString();
    await navigate(url.href);
    await wait(`${field(third)} && __ng.calls.some(call => call.command === "popup_inbox_finish")`);
  }
  async function point() {
    return evaluate(`(() => {
      const card = ${field(third)};
      const content = card.closest(".content");
      const viewport = content.getBoundingClientRect();
      const box = card.getBoundingClientRect();
      if (box.top + 20 > viewport.bottom - 70) content.scrollTop += box.top + 20 - viewport.bottom + 70;
      const shown = card.getBoundingClientRect();
      const x = Math.floor(shown.left + shown.width / 2);
      const y = Math.floor(shown.top + 20);
      if (document.elementFromPoint(x, y)?.closest(".q-card") !== card) throw new Error("Expected a real hit on Q3");
      return { x, y };
    })()`);
  }
  const drag = (type, position) => evaluate(`__TAURI_INTERNALS__.invoke("plugin:event|emit", {
    event: "tauri://drag-${type}", payload: { paths: ${JSON.stringify(paths)}, position: ${JSON.stringify(position)} }
  })`);
  const calls = names => evaluate(`__ng.calls.filter(call => ${JSON.stringify(names)}.includes(call.command))`);
  const ledger = () => calls(["popup_inbox_activate", "popup_show_window", "popup_inbox_layout"]);
  const marks = () => evaluate(`Array.from(document.querySelectorAll(${JSON.stringify(pane + " [data-drop-label]")}))
    .map(el => [el.getAttribute("data-note-member"), el.getAttribute("data-q-index"), el.getAttribute("data-drop-label"),
      getComputedStyle(el, "::before").outlineStyle, getComputedStyle(el, "::before").content,
      getComputedStyle(el, "::after").content, getComputedStyle(el).position,
      parseFloat(getComputedStyle(el, "::after").top) >= el.clientHeight])`);
  async function shot(name) {
    await mkdir(output, { recursive: true });
    const { data } = await send("Page.captureScreenshot", { format: "png", fromSurface: true });
    await writeFile(join(output, name + ".png"), Buffer.from(data, "base64"));
  }
  const variants = [["a", false, false], ["b", false, true], ["c", true, false], ["d", true, true]];
  let tested = 0;
  for (const [scenario, strict, focused] of variants) {
    if (selected && selected !== scenario) continue;
    for (const lang of ["zh", "en"]) for (const theme of ["light", "dark"]) {
      await prepare(strict, lang, theme);
      if (focused) {
        await runScenario(client, [{ click: note + " [data-reply-primary]" }], wait);
        await wait(`${field(editor)} === document.activeElement`);
      } else {
        await evaluate("document.activeElement.blur()");
      }
      const position = await point();
      const snapshots = await ledger();
      await evaluate(`window.dropSurface = { pane: ${field(pane)}, content: ${field(pane + " .content")},
        input: ${field(editor)}, focused: document.activeElement }`);
      await drag("enter", position);
      if (strict && !focused) {
        await wait('document.querySelector(".inbox-root").dataset.dragging === "yes"');
        assert.deepEqual(await marks(), []);
      } else {
        const aimed = focused ? note : third;
        const text = focused ? (lang === "zh" ? "松手添加到当前请求" : "Release to add to this request")
          : (lang === "zh" ? "松手添加到第 3 题" : "Release to add to question 3");
        await wait(`${field(aimed)}.hasAttribute("data-drop-label")`);
        assert.deepEqual(await marks(), [[focused ? "n1" : "q1", focused ? null : "2", text, "dashed", '""', JSON.stringify(text), "relative", focused]]);
        await shot(`${scenario}-${lang}-${theme}-900`);
      }
      await drag("drop", position);
      await wait('__ng.calls.some(call => call.command === "popup_drop_log" && call.args.entry.action === "drop")');
      const [{ args: { entry } }] = (await calls(["popup_drop_log"])).filter(call => call.args.entry.action === "drop");
      assert.deepEqual([entry.requestId, entry.target, entry.outcome, entry.paths],
        [focused ? "n1" : "q1", "card", strict && !focused ? "not_accepting" : "added", paths]);
      if (strict && !focused) {
        await wait(field(".inbox-notice"));
        assert.match(await evaluate(field(".inbox-notice") + ".textContent"),
          lang === "zh" ? /不接收附件/ : /does not take attachments/);
        assert.equal(await evaluate("document.querySelectorAll('.reply-file').length"), 0);
        await shot(`${scenario}-${lang}-${theme}-900`);
      } else {
        const destination = (focused ? note : third) + " .rf-name";
        await wait(field(destination));
        assert.equal(await evaluate(field(destination) + ".textContent"), "verification-report.pdf");
        assert.equal(await evaluate("document.querySelectorAll('.reply-file').length"), 1);
      }
      assert.deepEqual(await ledger(), snapshots);
      assert.equal(await evaluate(`dropSurface.pane === ${field(pane)} && dropSurface.content === ${field(pane + " .content")}
        && dropSurface.input === ${field(editor)} && dropSurface.focused === document.activeElement`), true);
      assert.deepEqual(await calls(["submit_popup", "cancel_popup"]), []);
      tested++;
    }
  }
  assert.deepEqual(errors, []);
  process.stdout.write(JSON.stringify({ scenarios: tested, screenshots: output, consoleErrors: errors.length }) + "\n");
}), { requestPages: true });
