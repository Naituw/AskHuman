// Unit tests for the Markdown table layout showcase & before-vs-after diff lab.
import { describe, it } from "node:test";
import assert from "node:assert/strict";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import { BUILTIN_CASES, PRESET_VIEWPORTS, loadExtraCases } from "./table-layout-lab-cases.mjs";
import {
  HTML_SANDBOX_MAX_BYTES,
  REPO_ROOT,
  buildLabHtml,
  formatCheckReport,
  loadVariantFromDirectory,
  parseCliArgs,
  preRenderCases,
  runMacWkWebViewRunner,
  transformDesktopCssForShadowDom,
  transformIosCssForShadowDom,
} from "./table-layout-lab.mjs";

describe("table-layout-lab cases & loader", () => {
  it("provides unique built-in cases covering historical bad cases and valid pipe tables", () => {
    assert.ok(BUILTIN_CASES.length >= 11);
    const ids = new Set();
    for (const c of BUILTIN_CASES) {
      assert.ok(c.id && !ids.has(c.id), `duplicate or empty id: ${c.id}`);
      ids.add(c.id);
      assert.ok(c.title.length > 0);
      assert.match(c.markdown, /\|[\s:-]+\|/);
    }
    assert.deepEqual(
      PRESET_VIEWPORTS.map((v) => v.width),
      [358, 560, 613, 720, 930],
    );
  });

  it("loads extra cases from external JSON and Markdown files", () => {
    const dir = mkdtempSync(path.join(os.tmpdir(), "table-lab-cases-"));
    try {
      const jsonPath = path.join(dir, "extra.json");
      writeFileSync(
        jsonPath,
        JSON.stringify([
          {
            id: "custom-1",
            title: "Custom JSON Table",
            markdown: "| A | B |\n| --- | --- |\n| x | y |",
          },
        ]),
      );
      const fromJson = loadExtraCases(jsonPath);
      assert.equal(fromJson.length, 1);
      assert.equal(fromJson[0].id, "custom-1");
      assert.equal(fromJson[0].category, "external");

      const mdPath = path.join(dir, "extra.md");
      writeFileSync(
        mdPath,
        [
          "# Doc",
          "",
          "## First Bad Case",
          "| Key | Value |",
          "| --- | --- |",
          "| foo | bar |",
          "",
          "Some prose paragraph.",
          "",
          "### Second Bad Case",
          "| C1 | C2 | C3 |",
          "| --- | :---: | ---: |",
          "| 1 | 2 | 3 |",
        ].join("\n"),
      );
      const fromMd = loadExtraCases(mdPath);
      assert.equal(fromMd.length, 2);
      assert.equal(fromMd[0].title, "First Bad Case");
      assert.equal(fromMd[1].title, "Second Bad Case");
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });
});

describe("table-layout-lab CLI & HTML generator", () => {
  it("parses CLI flags including repeatable --variant and --cases", () => {
    const opts = parseCliArgs([
      "--base",
      "ce63897b",
      "--label",
      "Plan A",
      "--variant",
      "Plan B=/tmp/plan-b",
      "--cases",
      "/tmp/a.md",
      "--cases",
      "/tmp/b.json",
      "--platform",
      "desktop",
      "--viewport",
      "720",
      "--check",
      "--strict",
      "--out",
      "/tmp/out.html",
    ]);
    assert.equal(opts.base, "ce63897b");
    assert.equal(opts.label, "Plan A");
    assert.deepEqual(opts.variants, [{ label: "Plan B", dir: "/tmp/plan-b" }]);
    assert.deepEqual(opts.extraCaseFiles, ["/tmp/a.md", "/tmp/b.json"]);
    assert.equal(opts.platform, "desktop");
    assert.equal(parseCliArgs(["--platform", "attachment"]).platform, "attachment");
    assert.equal(opts.viewport, 720);
    assert.equal(opts.check, true);
    assert.equal(opts.strict, true);
    assert.equal(opts.out, "/tmp/out.html");
  });

  it("transforms Desktop and iOS CSS for Shadow DOM isolation", () => {
    const dCss = transformDesktopCssForShadowDom(
      ":root { --bg: #fff; } .theme-dark { --bg: #000; }",
      "body { font-size: 14px; }",
      ".markdown-body table { width: max-content; }",
    );
    assert.match(dCss, /:host\{--bg:\s*#fff\}/);
    assert.ok(dCss.includes(":host(.theme-dark)"));
    assert.match(dCss, /\.desktop-stage\{font-size:\s*14px\}/);

    const iCss = transformIosCssForShadowDom(":root { --fg: #000; } body { margin: 0; }");
    assert.match(iCss, /:host\{--fg:\s*#000\}/);
    assert.match(iCss, /\.ios-body\{margin:\s*0\}/);
    assert.match(iCss, /font-size:\s*17px/);
  });

  it("pre-renders Desktop and iOS table wrappers with markdown-it", () => {
    const rendered = preRenderCases([BUILTIN_CASES[0]]);
    assert.match(rendered[0].desktopHtml, /<div class="table-block" data-cols="2" data-rows="3">/);
    assert.match(rendered[0].desktopHtml, /data-col-label="项目"/);
    assert.match(rendered[0].iosHtml, /<div class="table-block"><div class="table-scroll"><table>/);
  });

  it("builds a CSP-safe self-contained HTML report within AskHuman 256 KB sandbox limit", () => {
    const current = loadVariantFromDirectory(REPO_ROOT, "Current", "current");
    const dup = { ...current, id: "base", label: "Base" };
    const built = buildLabHtml({
      cases: BUILTIN_CASES,
      variants: [dup, current],
    });
    assert.ok(built.withinSandboxLimit, `expected <= ${HTML_SANDBOX_MAX_BYTES} bytes, got ${built.byteLength}`);
    assert.ok(built.html.startsWith("<!doctype html>"));
    assert.ok(built.html.includes("window.__TABLE_LAB__"));
    assert.ok(built.html.includes('data-platform="attachment"'));
    assert.match(current.attachmentCss, /\.attachment-preview-markdown\{[^}]*padding:/);
    // Must stay compatible with AskHuman's strict offline sandbox CSP (no iframes, no eval).
    assert.ok(!/<iframe\b/i.test(built.html));
    assert.ok(!/\bnew Function\b/.test(built.html));
    // Identical variants deduplicate CSS & JS factory payloads.
    const factoryMatches = built.html.match(/window\.__DESKTOP_FACTORIES__\[/g) || [];
    assert.equal(factoryMatches.length, 1);
  });

  it("fits the offline preview when both Desktop and iOS renderers changed", () => {
    const current = loadVariantFromDirectory(REPO_ROOT);
    const base = {
      ...current, id: "base", label: "Base",
      desktopJs: current.desktopJs + "\n// previous Desktop renderer\n",
      iosJs: current.iosJs + "\n// previous iOS renderer\n",
    };
    const built = buildLabHtml({ cases: BUILTIN_CASES, variants: [base, current] });
    assert.ok(built.withinSandboxLimit, `expected <= ${HTML_SANDBOX_MAX_BYTES} bytes, got ${built.byteLength}`);
  });

  it("flags the attachment grid with flush header and body cells in WebKit", {
    skip: process.platform !== "darwin" && "requires WKWebView",
  }, (t) => {
    const dir = mkdtempSync(path.join(os.tmpdir(), "table-lab-attachment-"));
    t.after(() => rmSync(dir, { recursive: true, force: true }));
    const current = loadVariantFromDirectory(REPO_ROOT);
    const grid = {
      ...current, id: "grid", label: "Old grid",
      attachmentCss: current.attachmentCss +
        ".attachment-preview-markdown th,.attachment-preview-markdown td{border:1px solid var(--border);padding:6px 10px}",
    };
    const sample = BUILTIN_CASES.find(c => c.id === "bc12-attachment-edges");
    const htmlPath = path.join(dir, "report.html");
    writeFileSync(htmlPath, buildLabHtml({ cases: [sample], variants: [grid, current] }).html);
    const { results, platforms } = runMacWkWebViewRunner({ htmlPath, viewports: [613] });
    assert.deepEqual(platforms, ["desktop", "attachment", "ios"]);
    const failures = results.filter(r => r.anomalies.some(a => a.code === "EDGE_NO_PADDING"));
    assert.deepEqual(failures.map(r => [r.variantId, r.platform]), [["grid", "attachment"]]);
    assert.deepEqual(failures[0].edges.map(e => [e.cell, e.side, e.border, e.padding]), [
      ["th", "left", 1, 0], ["th", "right", 1, 0],
      ["td", "left", 1, 0], ["td", "right", 1, 0],
    ]);
    const preview = results.find(r => r.platform === "attachment" && r.variantId === "current");
    assert.ok(preview.containerWidth < preview.viewport);
    assert.ok(preview.edges.every(e => e.border === 0));
  });

  it("preserves fitted widths inside a fractional list indent and under 150% WebKit zoom", {
    skip: process.platform !== "darwin" && "requires WKWebView",
  }, (t) => {
    const dir = mkdtempSync(path.join(os.tmpdir(), "table-lab-fit-"));
    t.after(() => rmSync(dir, { recursive: true, force: true }));
    const htmlPath = path.join(dir, "report.html");
    const cases = ["bc1-list-fractional-width", "bc13-four-col-scaled-fit"].map(id =>
      BUILTIN_CASES.find(c => c.id === id));
    writeFileSync(htmlPath, buildLabHtml({ cases, variants: [loadVariantFromDirectory(REPO_ROOT)] }).html);

    const [list] = runMacWkWebViewRunner({ htmlPath, platforms: ["ios"], viewports: [960] }).results;
    // The 1.25em list indent at 17px leaves 938.75px. The label must keep its full pixel budget.
    assert.equal(list.containerWidth, 939);
    const allocated = Math.round(list.colWidths[0]);
    assert.equal(list.fitCols[0], Number((allocated / 938.75 * 100).toFixed(4)) + "%");

    const [, scaled] = runMacWkWebViewRunner({
      htmlPath, platforms: ["desktop"], viewports: [720], pageZoom: 1.5,
    }).results;
    assert.equal(scaled.fitCols[1], "auto");
    assert.ok(scaled.colWidths[1] > 200, `Long column was squeezed to ${scaled.colWidths[1]}px`);
  });

  it("formats a concise before-vs-after WKWebView diff report", () => {
    const text = formatCheckReport({
      variants: [
        { id: "base", label: "Base (HEAD)" },
        { id: "current", label: "Plan A" },
      ],
      cases: [{ id: "bc3-two-col-both-capped", title: "BC #3" }],
      platforms: ["desktop"],
      viewports: [613],
      results: [
        {
          variantId: "base",
          caseId: "bc3-two-col-both-capped",
          platform: "desktop",
          viewport: 613,
          colWidths: [56, 557],
          tableHeight: 457,
          anomalies: [{ level: "err", code: "CRUSHED_COL" }],
        },
        {
          variantId: "current",
          caseId: "bc3-two-col-both-capped",
          platform: "desktop",
          viewport: 613,
          colWidths: [186, 427],
          tableHeight: 290,
          anomalies: [],
        },
      ],
    });
    assert.match(text, /\[Base \(HEAD\)\]\s+ERR: 1/);
    assert.match(text, /\[Plan A\]\s+ERR: 0/);
    assert.match(text, /base:\[56, 557\] H=457 !ERR:CRUSHED_COL\s+->\s+current:\[186, 427\] H=290/);
  });
});
