import { execFile } from "node:child_process";
import { copyFile, mkdir, mkdtemp, rm, symlink, writeFile } from "node:fs/promises";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { parseArgs, promisify } from "node:util";
import { withChrome, withVite } from "./popup-baseline-browser.mjs";
import { capturePage, normalizeCalls, normalizeDom } from "./popup-baseline-snapshot.mjs";

const ROOT = fileURLToPath(new URL("../..", import.meta.url));
const FIXTURE = "prototype/popup-baseline.html";
const FIXTURE_FILES = [FIXTURE, "prototype/popup-baseline-main.ts", "prototype/popup-baseline-mock.ts", "prototype/noteGroupLiveMock.ts"];
const HOSTS = ["standalone", "inbox"];
const FORMS = ["note", "question", "strict", "vertical", "sequential", "whats-next", "permission", "stop"];
const THEMES = ["light", "dark"];
const WIDTHS = [380, 420, 480, 600];
const HEIGHT = 720;
const DPR = 2;
const GIT = promisify(execFile);

const matrix = [];
for (const host of HOSTS) for (const form of FORMS) for (const theme of THEMES) for (const width of WIDTHS) {
  for (const lang of ["note", "question"].includes(form) ? ["zh", "en"] : ["zh"]) {
    matrix.push({ host, form, theme, width, lang, name: `${host}.${form}.${theme}.${width}.${lang}` });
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
  await withChrome(async ({ send, evaluate, navigate, events }) => {
    const errors = [];
    events.addEventListener("Runtime.exceptionThrown", ({ detail }) => {
      errors.push(detail.exceptionDetails.exception?.description ?? detail.exceptionDetails.text);
    });
    await send("Runtime.enable");
    for (const [index, cell] of cells.entries()) {
      const fixture = new URL(FIXTURE, base.endsWith("/") ? base : `${base}/`);
      for (const key of ["host", "form", "theme", "lang"]) fixture.searchParams.set(key, cell[key]);
      await send("Emulation.setDeviceMetricsOverride", { width: cell.width, height: HEIGHT, deviceScaleFactor: DPR, mobile: false });
      await send("Emulation.setEmulatedMedia", { features: [
        { name: "prefers-reduced-motion", value: "reduce" },
        { name: "prefers-color-scheme", value: cell.theme },
      ] });
      errors.length = 0;
      try {
        await navigate(fixture.href);
        const snapshot = await evaluate(`(${capturePage})(${JSON.stringify(cell.host)}, ${normalizeDom}, ${normalizeCalls})`);
        if (errors.length) throw new Error(errors.join("\n"));
        const { data } = await send("Page.captureScreenshot", { format: "png", captureBeyondViewport: false });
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
    out: { type: "string" }, url: { type: "string" }, ref: { type: "string" }, filter: { type: "string" }, help: { type: "boolean" },
  } });
  if (values.help) {
    console.log(`Usage: node scripts/development/popup-baseline.mjs --out DIR [--url BASE | --ref GIT_REF] [--filter SUBSTRING]

Without --url, start Vite on a free loopback port. --ref serves the selected commit from a temporary
worktree, using the current fixture and dependencies. --filter matches a substring of HOST.FORM.THEME.WIDTH.LANG.

Matrix (${matrix.length} cells):
  Hosts: ${HOSTS.join(", ")}. Expanded single-request inbox: no sidebar (0 px).
  Forms: ${FORMS.join(", ")}.
  Themes: ${THEMES.join(", ")}.
  Viewport: widths ${WIDTHS.join(", ")} px, height ${HEIGHT} px, DPR ${DPR}.
  Main area: 380 ≤ 400, 420 and 480 in (400, 520], 600 > 520 in both hosts.
  Language: zh for every form, en also for note and question.
  Platform and preferences: macOS solid material, reduced motion.`);
    return;
  }
  if (!values.out) throw new Error("--out DIR is required (see --help)");
  if (values.url && values.ref) throw new Error("--ref starts its own Vite server and cannot be used with --url");
  const cells = matrix.filter(cell => cell.name.includes(values.filter ?? ""));
  if (!cells.length) throw new Error(`No popup baseline cells match ${values.filter}`);
  const out = resolve(values.out);
  await mkdir(out, { recursive: true });
  const run = base => capture(cells, out, base);
  if (values.ref) await withRef(values.ref, tree => withVite(tree, run));
  else if (values.url) await run(values.url);
  else await withVite(ROOT, run);
}

main().catch(error => { console.error(error.message); process.exitCode = 1; });
