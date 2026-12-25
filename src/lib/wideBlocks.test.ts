import { describe, expect, it } from "vitest";
import { computeFitTableColumnWidths, formatFitTableColumnWidth, serializeTableToMarkdown, shouldDefaultWrap } from "./wideBlocks";

describe("shouldDefaultWrap", () => {
  const quote = "According to the document,\n\n  this paragraph should wrap in a narrow column.";

  it.each([null, undefined, "", "   ", "text", "txt", "plain", "plaintext", "markdown", "md", "log", "output", "prompt", "quote", "note", "doc", "  TeXT  extra", "\tMD\tmetadata  "])(
    "wraps document prose with info %j", language => expect(shouldDefaultWrap(language, quote)).toBe(true),
  );
  it.each(["rust", "ts", "js", "swift", "json", "yaml", "diff", "sh", "bash", "sql", "unknown", " TS text"])(
    "preserves an explicit language %j", language => expect(shouldDefaultWrap(language, quote)).toBe(false),
  );
  it.each([
    "a ╿ b", "╔══╗", "src\n├── main.ts\n└── styles.css", "\t+---+\nanything\n +==+===+ ",
    "  | name | state |\n  | a | ok | ", "NAME   STATUS   AGE\na      ready    5m\nlong   down     1m",
    "X   a\nxxx   b\nxxxxx   c", // starts at 4, 6 and 8 (within ±2 of column 6)
    "first   a   NAME\nlongname    ok\nx           y",
    "ID                 x\n服务名称           y\n后台任务部署名称   z", // value begins at column 20
    "ＩＤ               x\nサービス名         y\n后台任务部署名称   z",
  ])("preserves alignment in %j", text => expect(shouldDefaultWrap("log", text)).toBe(false));
  it.each([
    "", "document | with | pipes", "+---+\n| name |", "| x | prose\nprose | y |",
    "    indented\n    text\n    continues", "one   \ntwo   \nthree   ",
    "x   y   z   a   b", "AA   B\nXX   Y", "A  B\nC  D\nE  F",
    "x   y\nxxxxx   z\nxxxxxxxxx   q", "ID         x\n服务名称       y\n后台任务部署名称    z",
  ])("accepts prose or insufficient alignment evidence in %j", text => expect(shouldDefaultWrap("", text)).toBe(true));
});

describe("serializeTableToMarkdown", () => {
  it("copies the header and each body row once, preserving inline text and escaping pipes", () => {
    const table = document.createElement("table");
    table.innerHTML = '<thead><tr><th><b>Key</b> | id</th><th>Value</th></tr></thead>' +
      '<tbody><tr><td data-col-label="Key"> C:\\tmp </td><td>one  \r\n two<br>three</td></tr></tbody>' +
      '<tbody><tr><td></td><td><a href="/x">a|b</a></td></tr></tbody>' +
      '<tfoot><tr><td>Footer</td></tr></tfoot>';
    expect(serializeTableToMarkdown(table)).toBe([
      "| Key \\| id | Value |", "| --- | --- |", "| C:\\\\tmp | one two<br>three |", "|  | [a\\|b](/x) |",
    ].join("\n"));
  });
  it("preserves destinations, image alternatives and code spans containing backticks", () => {
    const table = document.createElement("table");
    table.innerHTML = '<tr><th>Value</th></tr><tr><td><a href="docs/a(b).md">] <code>name</code></a> ' +
      '<img alt="plot" data-local-image="/work/my plot.png" src="asset://token"> ' +
      '<img alt="web" src="https://example.com/chart"> <code>`a``b</code> <a>plain</a></td></tr>';
    expect(serializeTableToMarkdown(table).split("\n")[2]).toBe(
      "| [\\] `name`](<docs/a(b).md>) ![plot](</work/my plot.png>) ![web](https://example.com/chart) ``` `a``b ``` plain |",
    );
  });
  it("handles a header with no body, a table without thead, and an empty table", () => {
    const table = document.createElement("table");
    expect(serializeTableToMarkdown(table)).toBe("");
    table.innerHTML = "<thead><tr><th>Title</th></tr></thead>";
    expect(serializeTableToMarkdown(table)).toBe("| Title |\n| --- |");
    table.innerHTML = "<tr><td>Title</td></tr><tr><td>Body</td></tr>";
    expect(serializeTableToMarkdown(table)).toBe("| Title |\n| --- |\n| Body |");
  });
});

describe("computeFitTableColumnWidths", () => {
  it("pins short columns to natural width while leaving a single capped long column auto", () => {
    expect(computeFitTableColumnWidths([201.2, 56, 240], 930, 240)).toEqual([202, 56, null]);
  });

  it("applies the 28% soft cap (floor 120px) to short columns in narrower containers", () => {
    // 560 * 0.28 = 156.8 -> 156px; 360 * 0.28 = 100.8 -> clamped to 120px minimum.
    expect(computeFitTableColumnWidths([202, 56, 240], 560, 240)).toEqual([156, 56, null]);
    expect(computeFitTableColumnWidths([150, 240], 360, 240)).toEqual([120, null]);
  });

  it("allocates multiple capped columns with cube-root water-filling so medium columns are never crushed", () => {
    // Screenshot regression (613px container, 398px vs 4821px): col 1 gets 186px instead of collapsing to 56px.
    expect(computeFitTableColumnWidths([240, 240], 613, 240, [398, 4821])).toEqual([186, null]);
    // 3-col table with 1 short + 2 capped columns: short pinned, medium gets readable share, widest stays auto.
    expect(computeFitTableColumnWidths([56, 240, 240], 700, 240, [56, 398, 4821])).toEqual([56, 195, null]);
    // Barely-capped column on a wide screen is capped at its true uncapped width (<= u_i), never bloated.
    expect(computeFitTableColumnWidths([240, 240], 930, 240, [250, 4821])).toEqual([250, null]);
    // Two equal capped columns whose uncapped widths both fit share space symmetrically.
    expect(computeFitTableColumnWidths([240, 240], 930, 240, [260, 260])).toEqual([465, null]);
    // Fallback without uncappedWidths splits equally and leaves the widest capped column auto.
    expect(computeFitTableColumnWidths([240, 240], 930, 240)).toEqual([465, null]);
    expect(computeFitTableColumnWidths([130, 56, 240, 239.4], 930, 240)).toEqual([130, 56, null, 372]);
    // Extreme asymmetry still honors the 120px readability floor for capped columns.
    expect(computeFitTableColumnWidths([240, 240], 613, 240, [245, 80000])).toEqual([120, null]);
  });

  it("returns null when no explicit colgroup is needed or inputs are degenerate", () => {
    expect(computeFitTableColumnWidths([56, 80, 90], 930, 240)).toBeNull();
    expect(computeFitTableColumnWidths([100], 930, 240)).toBeNull();
    expect(computeFitTableColumnWidths([0, 240], 930, 240)).toBeNull();
    expect(computeFitTableColumnWidths([100, 240], 0, 240)).toBeNull();
  });
});

describe("formatFitTableColumnWidth", () => {
  it("formats fitted column widths as container percentages rounded to 4 decimals", () => {
    expect(formatFitTableColumnWidth(160, 800)).toBe("20%");
    expect(formatFitTableColumnWidth(180, 930)).toBe("19.3548%");
  });

  it("clamps percentages at 100% and falls back to px for invalid container widths", () => {
    expect(formatFitTableColumnWidth(1200, 800)).toBe("100%");
    expect(formatFitTableColumnWidth(180, 0)).toBe("180px");
    expect(formatFitTableColumnWidth(180, Number.NaN)).toBe("180px");
    expect(formatFitTableColumnWidth(180, Number.POSITIVE_INFINITY)).toBe("180px");
  });
});
