import { describe, expect, it } from "vitest";
import { serializeTableToMarkdown, shouldDefaultWrap } from "./wideBlocks";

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
      "| Key \\| id | Value |", "| --- | --- |", "| C:\\\\tmp | one two three |", "|  | [a\\|b](/x) |",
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
