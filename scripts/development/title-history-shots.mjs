// Screenshots of the session title history UI (docs/specs/session-title-sync.md §7) drawn by the product's own
// components over mock IPC: the popup's title strip and Agent card, and the History window's search. Writes PNGs to
// the output directory (default /tmp/askhuman-title-history-shots) and fails on any page error.
//
//   node scripts/development/title-history-shots.mjs [outputDir]
import assert from "node:assert/strict";
import { mkdir, writeFile } from "node:fs/promises";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { runScenario, withChrome, withVite } from "./popup-baseline-browser.mjs";

const root = fileURLToPath(new URL("../..", import.meta.url));
const output = process.argv[2] ?? "/tmp/askhuman-title-history-shots";
const field = (selector) => `document.querySelector(${JSON.stringify(selector)})`;
const exists = (selector) => `!!${field(selector)}`;

await withVite(root, (base) =>
  withChrome(async (client) => {
    const { send, evaluate, events, navigate } = client;
    const errors = [];
    events.addEventListener("Runtime.exceptionThrown", ({ detail }) =>
      errors.push(detail.exceptionDetails.exception?.description ?? detail.exceptionDetails.text),
    );
    events.addEventListener("Runtime.consoleAPICalled", ({ detail }) => {
      if (detail.type === "error") errors.push(detail.args.map((arg) => arg.value ?? arg.description).join(" "));
    });
    await send("Runtime.enable");
    await mkdir(output, { recursive: true });

    const metrics = (width, height) =>
      send("Emulation.setDeviceMetricsOverride", { width, height, deviceScaleFactor: 2, mobile: false });
    const paint = () => evaluate("new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve)))");
    const wait = (condition) =>
      evaluate(`(async () => {
        const deadline = performance.now() + 8000;
        while (performance.now() < deadline) {
          if (${condition}) return;
          await new Promise((resolve) => setTimeout(resolve, 30));
        }
        throw new Error(${JSON.stringify(`Timed out: ${condition}`)});
      })()`);
    const run = (steps) => runScenario(client, steps, wait);
    const shot = async (name) => {
      await paint();
      const { data } = await send("Page.captureScreenshot", { format: "png", fromSurface: true });
      await writeFile(join(output, `${name}.png`), Buffer.from(data, "base64"));
      process.stdout.write(`${name}.png\n`);
    };
    const open = async (page, params, size) => {
      await metrics(...size);
      const url = new URL(`prototype/${page}`, base);
      url.search = new URLSearchParams(params).toString();
      await navigate(url.href);
    };

    // ---- The popup's title strip and the menu behind its button -------------------------------------------------
    for (const theme of ["light", "dark"]) {
      await open(
        "popup-session-title-frame.html",
        { variant: "strip", platform: "mac", theme, title: "设计会话标题同步与历史", history: "4", w: "600", h: "520" },
        [700, 640],
      );
      await wait(`${exists(".session-strip-title")} && ${exists("[data-testid=title-history-button]")}`);
      await shot(`popup-strip-${theme}`);
      await run([{ click: "[data-testid=title-history-button]" }]);
      await wait(exists("[data-testid=title-history-panel]"));
      await shot(`popup-menu-${theme}`);
      assert.equal(await evaluate(`${field("[data-testid=title-history-button]")}.getAttribute("aria-expanded")`), "true");
    }

    // Seven titles: the menu folds to the newest six and expands on request.
    await open(
      "popup-session-title-frame.html",
      { variant: "strip", platform: "mac", theme: "light", title: "Redesign the popup title strip for narrow windows", history: "7", w: "600", h: "520" },
      [700, 700],
    );
    await wait(exists("[data-testid=title-history-button]"));
    await run([{ click: "[data-testid=title-history-button]" }]);
    await wait(exists("[data-testid=session-title-expand]"));
    await shot("popup-menu-folded");
    await run([{ click: "[data-testid=session-title-expand]" }]);
    await wait(`document.querySelectorAll("[data-testid=session-title-row]").length === 7`);
    await shot("popup-menu-expanded");

    // A session with one title keeps the strip exactly as it was.
    await open(
      "popup-session-title-frame.html",
      { variant: "strip", platform: "mac", theme: "light", title: "修复登录页 Safari 样式错位", history: "1", w: "600", h: "520" },
      [700, 640],
    );
    await wait(exists(".session-strip-title"));
    await paint();
    assert.equal(await evaluate(exists("[data-testid=title-history-button]")), false);
    await shot("popup-strip-single-title");

    // ---- The Agent chip's card --------------------------------------------------------------------------------
    await open(
      "popup-session-title-frame.html",
      { variant: "strip", platform: "mac", theme: "light", title: "设计会话标题同步与历史", history: "4", w: "600", h: "620", hover: "agent" },
      [700, 880],
    );
    await wait(exists("[data-testid=source-titles]"));
    await shot("popup-agent-card");

    // ---- The History window -------------------------------------------------------------------------------------
    for (const [theme, lang] of [["light", "zh"], ["dark", "en"]]) {
      await open("title-history.html", { all: "1", theme, lang }, [1180, 760]);
      await wait(`document.querySelectorAll(".entry").length > 5`);
      await shot(`history-list-${theme}-${lang}`);
      await run([{ click: ".search-input" }, { type: "hopper" }]);
      await wait(`${exists("[data-testid=history-alias-badge]")} && ${exists("[data-testid=history-session-row]")}`);
      await shot(`history-search-hopper-${theme}-${lang}`);
      assert.ok((await evaluate(`document.querySelectorAll("[data-testid=history-alias-badge]").length`)) >= 3);
      assert.equal(await evaluate(`document.querySelectorAll("[data-testid=history-session-row]").length`), 1);
      assert.equal(await evaluate(exists("[data-testid=history-other-periods]")), true);
    }

    await open("title-history.html", { all: "1", theme: "light", lang: "zh", period: "1" }, [1180, 760]);
    await wait(exists("[data-testid=history-period-chip]"));
    await shot("history-period");

    assert.deepEqual(errors, [], `page errors:\n${errors.join("\n")}`);
  }),
);
