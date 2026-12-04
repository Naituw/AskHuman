import { execFile } from "node:child_process";
import { copyFile, mkdir, mkdtemp, rm, symlink, writeFile } from "node:fs/promises";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { parseArgs, promisify } from "node:util";
import { runScenario, withChrome, withVite } from "./popup-baseline-browser.mjs";
import { mixedMiniScenario, mixedMultiLastScenario, mixedReady, mixedScenarios, scenarios, splitScenarios, visible } from "./popup-baseline-scenarios.mjs";
import { capturePage, groupAddress, normalizeCalls, normalizeDom, waitForSettled } from "./popup-baseline-snapshot.mjs";

const ROOT = fileURLToPath(new URL("../..", import.meta.url));
const FIXTURE = "prototype/popup-baseline.html";
const FIXTURE_FILES = [FIXTURE, "prototype/popup-baseline-main.ts", "prototype/popup-baseline-mock.ts", "prototype/requestPageLiveMock.ts"];
const HOSTS = ["standalone", "inbox"];
const FORMS = ["note", "question", "strict", "vertical", "sequential", "whats-next", "permission", "stop"];
const THEMES = ["light", "dark"];
const WIDTHS = [380, 420, 480, 600];
const NOTICE_FORMS = {
  "question-escalated": ".qr-banner-action",
  "question-draft": ".draft-banner",
  "question-dev": ".dev-verification",
  "question-dev-profile": ".dev-verification",
  "confirm-warning": ".permission-diff-status.status-protected_path:not(.loading)",
};
const HEIGHT = 720;
const DPR = 2;
const GIT = promisify(execFile);

export const matrix = [];
export const splitMatrix = [];
function addCell(host, form, theme, width, lang, scenario, ready) {
  const name = [host, form, theme, width, lang, ...(scenario ? [scenario.name] : [])].join(".");
  matrix.push({ host, form, theme, width, lang, name, scenario, ready });
}

for (const host of HOSTS) for (const form of FORMS) for (const theme of THEMES) for (const width of WIDTHS) {
  for (const lang of ["note", "question"].includes(form) ? ["zh", "en"] : ["zh"]) {
    addCell(host, form, theme, width, lang);
  }
}
for (const host of HOSTS) for (const [form, selector] of Object.entries(NOTICE_FORMS)) {
  if (form === "question-draft" && host === "standalone") continue;
  for (const width of [420, 600]) addCell(host, form, "light", width, "zh", undefined, visible(selector));
}
for (const scenario of scenarios) {
  for (const host of scenario.host ? [scenario.host] : HOSTS) {
    for (const theme of scenario.dark ? THEMES : ["light"]) {
      for (const width of scenario.widths ?? [420, 600]) addCell(host, scenario.form, theme, width, "zh", scenario);
    }
  }
}
for (const theme of THEMES) for (const width of [566, 606, 666, 786]) for (const lang of ["en", "zh"]) {
  addCell("inbox", "mixed", theme, width, lang, undefined, mixedReady(width - 186));
}
for (const [lang, theme] of [["en", "light"], ["zh", "dark"]]) for (const scenario of mixedScenarios(lang)) {
  const ready = mixedReady(654, { bystander: true, error: scenario.name === "question-init-error" });
  addCell("inbox", "mixed", theme, 900, lang, scenario, ready);
}
for (const theme of THEMES) for (const lang of ["en", "zh"]) {
  const noteCount = theme === "light" && lang === "en" ? 1 : 2;
  addCell("inbox", "mixed", theme, 900, lang, mixedMiniScenario(lang, noteCount), mixedReady(654, { bystander: true, noteCount }));
}
for (const [lang, theme] of [["en", "light"], ["zh", "dark"]]) {
  for (const width of [606, 900]) for (const flow of ["sequential", "vertical"]) {
    const scenario = mixedMultiLastScenario(lang, flow, width);
    addCell("inbox", "mixed", theme, width, lang, scenario, scenario.ready);
  }
}

for (const theme of THEMES) for (const lang of ["en", "zh"]) {
  for (const scenario of splitScenarios(lang)) {
    splitMatrix.push({ host: "inbox", form: "split", width: 606, theme, lang,
      name: `inbox.split.${theme}.606.${lang}.${scenario.name}`, scenario, ready: scenario.ready });
  }
}

async function withRef(ref, run) {
  const temp = await mkdtemp(join("/tmp", "popup-baseline-ref-"));
  const tree = join(temp, "checkout");
  try {
    await GIT("git", ["worktree", "add", "--detach", tree, ref], { cwd: ROOT });
    try {
      await symlink(join(ROOT, "node_modules"), join(tree, "node_modules"), "dir");
      // Use the same fixtures for both revisions, including refs that predate the harness.
      await mkdir(join(tree, "src", "prototype"), { recursive: true });
      await Promise.all(FIXTURE_FILES.map(file => copyFile(join(ROOT, "src", file), join(tree, "src", file))));
      await run(tree);
    } finally {
      await GIT("git", ["worktree", "remove", "--force", tree], { cwd: ROOT });
    }
  } finally {
    await rm(temp, { recursive: true, force: true });
  }
}

async function capture(cells, out, base) {
  const start = performance.now();
  await withChrome(async client => {
    const { send, evaluate, navigate, events } = client;
    const errors = [];
    events.addEventListener("Runtime.exceptionThrown", ({ detail }) => {
      errors.push(detail.exceptionDetails.exception?.description ?? detail.exceptionDetails.text);
    });
    await send("Runtime.enable");
    for (const [index, cell] of cells.entries()) {
      const fixture = new URL(FIXTURE, base.endsWith("/") ? base : `${base}/`);
      for (const key of ["host", "form", "theme", "lang"]) fixture.searchParams.set(key, cell[key]);
      if (cell.scenario) fixture.searchParams.set("scenario", cell.scenario.name);
      await send("Emulation.setDeviceMetricsOverride", { width: cell.width, height: HEIGHT, deviceScaleFactor: DPR, mobile: false });
      await send("Emulation.setEmulatedMedia", { features: [
        { name: "prefers-reduced-motion", value: "reduce" },
        { name: "prefers-color-scheme", value: cell.theme },
      ] });
      errors.length = 0;
      try {
        await send("Input.dispatchMouseEvent", { type: "mouseMoved", x: -1, y: -1 });
        await navigate(fixture.href);
        const settle = (condition = "true") => evaluate(
          `(${waitForSettled})(${JSON.stringify(cell.host)}, ${JSON.stringify(cell.scenario?.status ?? null)}, () => (${condition}))`,
        );
        await settle(cell.ready);
        if (cell.scenario?.steps.length) {
          await runScenario(client, cell.scenario.steps, settle);
          if (!cell.scenario.preserveHover) await send("Input.dispatchMouseEvent", { type: "mouseMoved", x: -1, y: -1 });
          await settle();
        }
        if (cell.scenario?.cropTo) {
          const size = await evaluate(`(() => {
            const { width, height } = document.querySelector(${JSON.stringify(cell.scenario.cropTo)}).getBoundingClientRect();
            return { width: Math.ceil(width), height: Math.ceil(height) };
          })()`);
          await send("Emulation.setDeviceMetricsOverride", { ...size, deviceScaleFactor: DPR, mobile: false });
          await settle();
        }
        // Sample the settled surface before the DOM snapshot's synchronous style and layout reads.
        const { data } = await send("Page.captureScreenshot", { format: "png", captureBeyondViewport: false });
        const addressOf = cell.host === "inbox" && ["group", "mixed"].includes(cell.form) && cell.scenario?.name !== "mini" ? groupAddress : null;
        const snapshot = await evaluate(`(${capturePage})(${normalizeDom}, ${normalizeCalls}, ${addressOf})`);
        if (errors.length) throw new Error(errors.join("\n"));
        await Promise.all([
          ...Object.entries(snapshot).map(([key, value]) =>
            writeFile(join(out, `${cell.name}.${key}.json`), `${JSON.stringify(value, null, 2)}\n`)),
          writeFile(join(out, `${cell.name}.png`), Buffer.from(data, "base64")),
        ]);
      } catch (error) {
        throw new Error(`Capture failed in ${cell.name}: ${errors.join("\n") || error.message}`, { cause: error });
      }
      if ((index + 1) % 20 === 0) console.log(`Captured ${index + 1}/${cells.length} cells`);
    }
  });
  console.log(`Captured ${cells.length} cells in ${((performance.now() - start) / 1000).toFixed(1)}s → ${out}`);
}

async function main() {
  const { values } = parseArgs({ options: {
    out: { type: "string" }, url: { type: "string" }, ref: { type: "string" }, filter: { type: "string" },
    split: { type: "boolean" }, help: { type: "boolean" },
  } });
  if (values.help) {
    console.log(`Usage: node scripts/development/popup-baseline.mjs --out DIR [--url BASE | --ref GIT_REF] [--filter SUBSTRING] [--split]

Without --url, start Vite on a free loopback port. --ref serves the selected commit from a temporary
worktree, using the current fixture and dependencies. --filter matches a substring of HOST.FORM.THEME.WIDTH.LANG[.SCENARIO].
--split captures the separate ${splitMatrix.length}-cell question-boundary matrix at a 420 px main width.

Matrix (${matrix.length} cells):
  Hosts: ${HOSTS.join(", ")}. Expanded single-request inbox: no sidebar (0 px).
  Forms: ${FORMS.join(", ")}.
  Themes: ${THEMES.join(", ")}.
  Viewport: widths ${WIDTHS.join(", ")} px, height ${HEIGHT} px, DPR ${DPR}.
  Main area: 380 ≤ 400, 420 and 480 in (400, 520], 600 > 520 in both hosts.
  Language: zh for every form, en also for note and question.
  Notices: ${Object.keys(NOTICE_FORMS).join(", ")} (420 and 600 px, light, draft restored in inbox only).
  Scenarios: ${[...new Set(scenarios.map(scenario => scenario.name))].join(", ")}.
  Scenario widths: 420 and 600 px for single requests, 600 and 900 px for groups and multi-request lists.
  Mixed inbox: en/zh × light/dark at 566/606/666/786 px, plus editing, sending, cancel-confirm, question-init-error and mini at 900 px.
  Mixed inbox at the last question: sequential and vertical at 606/900 px (English light, Chinese dark).
  Platform and preferences: macOS solid material, reduced motion.`);
    return;
  }
  if (!values.out) throw new Error("--out DIR is required (see --help)");
  if (values.url && values.ref) throw new Error("--ref starts its own Vite server and cannot be used with --url");
  const cells = (values.split ? splitMatrix : matrix).filter(cell => cell.name.includes(values.filter ?? ""));
  if (!cells.length) throw new Error(`No popup baseline cells match ${values.filter}`);
  const out = resolve(values.out);
  await mkdir(out, { recursive: true });
  const run = base => capture(cells, out, base);
  if (values.ref) await withRef(values.ref, tree => withVite(tree, run));
  else if (values.url) await run(values.url);
  else await withVite(ROOT, run);
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  main().catch(error => { console.error(error.message); process.exitCode = 1; });
}
