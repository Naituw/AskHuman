import assert from "node:assert/strict";
import { fileURLToPath } from "node:url";
import { runScenario, withChrome, withVite } from "./popup-baseline-browser.mjs";

// Closing the attachment preview hands the focus back to the attachment that opened it, and leaves the page where the
// reader scrolled to while the preview was open. jsdom does not scroll on focus(), so this runs in Chrome (with scroll
// anchoring off, as in WebKit, so that only the focus can move the page).
const root = fileURLToPath(new URL("../..", import.meta.url));
const pane = ".inbox-request:not([inert])";
const cases = [
  { name: "question", form: "question", scenario: "preview", chip: '.attachment[data-attachment-index="0"]' },
  { name: "group", form: "group", scenario: "group-preview", chip: `${pane} .attachment[data-attachment-index="0"]:has([data-find-seg="n2:att-0"])` },
];
const selected = process.argv[2];
const query = selector => `document.querySelector(${JSON.stringify(selector)})`;

await withVite(root, base => withChrome(async client => {
  const { evaluate, send, navigate, events } = client;
  const errors = [];
  events.addEventListener("Runtime.exceptionThrown", ({ detail }) => errors.push(detail.exceptionDetails.exception?.description ?? detail.exceptionDetails.text));
  await send("Runtime.enable");
  await send("Emulation.setDeviceMetricsOverride", { width: 900, height: 720, deviceScaleFactor: 1, mobile: false });
  await send("Emulation.setEmulatedMedia", { features: [{ name: "prefers-reduced-motion", value: "reduce" }] });
  const wait = condition => evaluate(`(async () => {
    const deadline = performance.now() + 8000;
    while (performance.now() < deadline) {
      if (${condition}) return;
      await new Promise(requestAnimationFrame);
    }
    throw new Error(${JSON.stringify("Timed out: " + condition)});
  })()`);
  const page = chip => evaluate(`(() => ({
    scrollTop: ${query(chip)}.closest(".content").scrollTop,
    focusedChip: document.activeElement === ${query(chip)},
  }))()`);
  let tested = 0;
  for (const { name, form, scenario, chip } of cases) {
    if (selected && selected !== name) continue;
    for (const readingAt of [0, 300]) {
      const url = new URL("prototype/popup-baseline.html", base);
      url.search = new URLSearchParams({ host: "inbox", form, theme: "light", lang: "zh", scenario }).toString();
      await navigate(url.href);
      await wait(`!!${query(chip)}`);
      // A tall block in front of the attachments puts them far outside the viewport once the reader scrolls up.
      await evaluate(`(() => {
        const spacer = document.createElement("div");
        spacer.style.cssText = "height: 1400px; flex: none;";
        const chip = ${query(chip)};
        chip.closest(".content").style.overflowAnchor = "none";
        const row = chip.closest(".attachments") ?? chip.parentElement;
        row.parentElement.insertBefore(spacer, row);
      })()`);
      await runScenario(client, [{ click: chip }], wait);
      await wait(`!!${query(`${form === "group" ? pane + " " : ""}.attachment-preview-divider`)}?.getClientRects().length`);
      await evaluate(`${query(chip)}.closest(".content").scrollTop = ${readingAt}`);
      assert.equal((await page(chip)).scrollTop, readingAt);
      await evaluate(`Array.from(document.querySelectorAll(".attachment-preview button")).find(button => button.textContent.trim() === "×").setAttribute("data-close", "")`);
      await runScenario(client, [{ click: ".attachment-preview [data-close]" }], wait);
      await wait(`!${query(".attachment-preview-divider")}?.getClientRects().length`);
      await evaluate("new Promise(requestAnimationFrame)");
      assert.deepEqual(await page(chip), { scrollTop: readingAt, focusedChip: true }, `${name}: closing the preview from scrollTop ${readingAt}`);
      tested++;
    }
  }
  assert.deepEqual(errors, []);
  process.stdout.write(JSON.stringify({ scenarios: tested, consoleErrors: errors.length }) + "\n");
}));
