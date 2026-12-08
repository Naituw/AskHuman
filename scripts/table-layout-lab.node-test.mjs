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
    // Must stay compatible with AskHuman's strict offline sandbox CSP (no iframes, no eval).
    assert.ok(!/<iframe\b/i.test(built.html));
    assert.ok(!/\bnew Function\b/.test(built.html));
    // Identical variants deduplicate CSS & JS factory payloads.
    const factoryMatches = built.html.match(/window\.__DESKTOP_FACTORIES__\[/g) || [];
    assert.equal(factoryMatches.length, 1);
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
