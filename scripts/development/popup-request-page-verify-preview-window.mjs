import assert from "node:assert/strict";
import { fileURLToPath } from "node:url";
import { runScenario, withChrome, withVite } from "./popup-baseline-browser.mjs";

// The inbox window grows for the attachment preview and shrinks back. While native changes it, the page stays pinned
// to the wide canvas, and native publishes the responsive layout only after the viewport has settled. The baseline
// mock keeps one fixed window, so this script models the real one: the viewport widens before the commit and narrows
// before the responsive allocation is returned. Opening and closing the preview must leave the reader's place where it
// was. A page that lets its main column spread over the still-wide window while the preview closes shortens itself and
// clamps the scroll position (WebKit has no scroll anchoring to hide it, so Chrome runs with anchoring off).
const root = fileURLToPath(new URL("../..", import.meta.url));
const pane = ".inbox-request:not([inert])";
const cases = [
  { name: "question", form: "question", scenario: "preview", width: 560, chip: '.attachment[data-attachment-index="0"]', scope: "" },
  { name: "group", form: "group", scenario: "group-preview", width: 900, chip: `${pane} .attachment[data-attachment-index="0"]:has([data-find-seg="n2:att-0"])`, scope: `${pane} ` },
];
const selected = process.argv[2];
const query = selector => `document.querySelector(${JSON.stringify(selector)})`;
const height = 720;

await withVite(root, base => withChrome(async client => {
  const { evaluate, send, navigate, events } = client;
  const errors = [];
  events.addEventListener("Runtime.exceptionThrown", ({ detail }) => errors.push(detail.exceptionDetails.exception?.description ?? detail.exceptionDetails.text));
  await send("Runtime.enable");
  await send("Emulation.setEmulatedMedia", { features: [{ name: "prefers-reduced-motion", value: "reduce" }] });
  await send("Runtime.addBinding", { name: "__setViewport" });
  events.addEventListener("Runtime.bindingCalled", async ({ detail }) => {
    if (detail.name !== "__setViewport") return;
    await send("Emulation.setDeviceMetricsOverride", { width: JSON.parse(detail.payload).width, height, deviceScaleFactor: 1, mobile: false });
    await evaluate("window.__viewportResolved()");
  });
  const wait = condition => evaluate(`(async () => {
    const deadline = performance.now() + 8000;
    while (performance.now() < deadline) {
      if (${condition}) return;
      await new Promise(requestAnimationFrame);
    }
    throw new Error(${JSON.stringify("Timed out: " + condition)});
  })()`);
  const settle = milliseconds => evaluate(`new Promise(resolve => setTimeout(resolve, ${milliseconds}))`);
  const content = `document.querySelector(".inbox-request:not([inert]) .content")`;
  const scrollTop = () => evaluate(`${content}.scrollTop`);
  let tested = 0;
  for (const { name, form, scenario, width, chip, scope } of cases) {
    if (selected && selected !== name) continue;
    await send("Emulation.setDeviceMetricsOverride", { width, height, deviceScaleFactor: 1, mobile: false });
    const url = new URL("prototype/popup-baseline.html", base);
    url.search = new URLSearchParams({ host: "inbox", form, theme: "light", lang: "zh", scenario }).toString();
    await navigate(url.href);
    await wait(`!!${query(chip)}`);
    await evaluate(`(() => {
      // Long text in front of the attachments, so that the width of the column decides the height of the page.
      const text = document.createElement("div");
      text.innerHTML = Array.from({ length: 8 }, (_, index) => "<p style='margin: 12px 0'>Paragraph " + index
        + ": the quick brown fox jumps over the lazy dog, again and again, and this sentence is long enough to wrap onto a second line when the column is narrower than 900 points.</p>").join("");
      const chip = ${query(chip)};
      const row = chip.closest(".attachments") ?? chip.parentElement;
      row.parentElement.insertBefore(text, row);
      chip.closest(".content").style.overflowAnchor = "none";
      // The native window: the main column keeps its width, the window gains the preview column and loses it again.
      const preview = 700, gap = 6;
      let revision = 1000, current = innerWidth, canvas = innerWidth, target = innerWidth, wide = false, main = null, left = 0;
      const allocation = frozen => ({
        revision, sidebarWidth: left ? left - gap : 0, sidebarPreferred: 240, mainWidth: main, mainHeight: ${height},
        previewWidth: wide ? preview : 0, frame: { x: 0, y: 0, width: current, height: ${height} },
        canvas: { left, width: canvas, height: ${height}, frozen }, limited: false, collapsed: false,
      });
      const viewport = width => new Promise(resolve => {
        window.__viewportResolved = resolve;
        window.__setViewport(JSON.stringify({ width }));
      });
      const native = {
        async popup_inbox_layout(args) {
          revision++; wide = !!args.preview; left = args.sidebar ? 240 + gap : 0;
          main ??= innerWidth - left;
          target = left + main + (wide ? gap + preview : 0);
          if (target > canvas) { await viewport(target); canvas = target; }
          return allocation(true);
        },
        async popup_inbox_commit() { current = target; return allocation(true); },
        async popup_inbox_finish() {
          canvas = current;
          await viewport(current);
          return allocation(false);
        },
      };
      const internals = window.__TAURI_INTERNALS__;
      const invoke = internals.invoke;
      internals.invoke = (command, args, options) => native[command] ? native[command](args) : invoke(command, args, options);
    })()`);
    // The page is settled in the window it was first laid out for before the reader opens anything.
    await evaluate(`${query(chip)}.scrollIntoView({ block: "nearest" })`);
    await settle(500);
    const beforeOpen = await scrollTop();
    await runScenario(client, [{ click: chip }], wait);
    await wait(`!!${query(`${scope}.attachment-preview-divider`)}?.getClientRects().length`);
    await settle(200);
    assert.equal(await scrollTop(), beforeOpen, `${name}: opening the preview must not move the page`);
    // Read at the very end of the page: the position a shorter page would clamp.
    await evaluate(`${content}.scrollTop = ${content}.scrollHeight`);
    await settle(200);
    const reading = await scrollTop();
    assert.ok(reading > beforeOpen, `${name}: the page has somewhere to scroll to`);
    await evaluate(`Array.from(document.querySelectorAll(${JSON.stringify(`${scope}.attachment-preview button`)})).find(button => button.textContent.trim() === "×").setAttribute("data-close", "")`);
    await runScenario(client, [{ click: `${scope}.attachment-preview [data-close]` }], wait);
    await wait(`!${query(`${scope}.attachment-preview-divider`)}?.getClientRects().length`);
    await settle(300);
    assert.equal(await scrollTop(), reading, `${name}: closing the preview must leave the reader's place`);
    tested++;
  }
  assert.deepEqual(errors, []);
  process.stdout.write(JSON.stringify({ scenarios: tested, consoleErrors: errors.length }) + "\n");
}));
