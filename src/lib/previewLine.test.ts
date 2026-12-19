// @vitest-environment node
import { describe, expect, it } from "vitest";
import fixtureFile from "../../ios/Fixtures/preview-line/cases.json";
import { clipPreview, flattenMarkdown, PREVIEW_LINE_MAX, previewLine } from "./previewLine";

interface FixtureCase {
  name: string;
  text: string;
  max: number;
  expected: string;
}

const fixture = fixtureFile as { maxChars: number; cases: FixtureCase[] };

describe("previewLine", () => {
  it("uses the limit of the shared fixture", () => {
    expect(PREVIEW_LINE_MAX).toBe(fixture.maxChars);
  });

  it("matches every case in ios/Fixtures/preview-line/cases.json", () => {
    expect(fixture.cases.length).toBeGreaterThan(0);
    for (const c of fixture.cases) {
      expect(previewLine(c.text, c.max), c.name).toBe(c.expected);
    }
  });

  it("gives the same preview whether or not the rest of a long text was read", () => {
    const report = ["## Summary", ...Array.from({ length: 400 }, (_, i) => `- step ${i} finished and **checked**`)].join("\n");
    const texts = [report, ...fixture.cases.map(c => c.text)];
    for (const text of texts) {
      for (const max of [1, 5, 20, 100]) {
        expect(previewLine(text, max)).toBe(clipPreview(flattenMarkdown(text), max));
      }
    }
  });

  it("stops reading a long text soon after it has enough to fill the preview", () => {
    const lines = Array.from({ length: 5_000 }, (_, i) => `line ${i}`).join("\n");
    const read = flattenMarkdown(lines, 10);
    expect(read.length).toBeGreaterThan(10);
    expect(read.length).toBeLessThan(40);
    expect(flattenMarkdown(lines).length).toBeGreaterThan(40_000);
  });

  it("counts characters, not UTF-16 units, when it decides it has read enough", () => {
    // Three lines of 20 emoji, with their separators, are 62 characters but 122 UTF-16 units: more units than the
    // limit, fewer characters, so the line after them must still be read.
    const emoji = "😀".repeat(20);
    expect(previewLine([emoji, emoji, emoji, "end"].join("\n"), 100)).toBe(`${emoji} ${emoji} ${emoji} end`);
  });

  it("bounds the work for long plain text and cuts huge Markdown at 100 Unicode scalars", () => {
    const paragraph = "🧭".repeat(100_000);
    expect(flattenMarkdown(paragraph, 100).length).toBeLessThan(600);
    expect(previewLine(paragraph)).toBe("🧭".repeat(100) + "…");
    const text = "## **" + "🧭".repeat(99) + "界" + " [more](url)".repeat(100_000) + "**";
    expect(previewLine(text)).toBe("🧭".repeat(99) + "界…");
    expect(previewLine("**" + "🧭".repeat(100) + "**")).toBe("🧭".repeat(100));
  });

  it("does not expose a link title containing a code span across the prefix boundary", () => {
    const text = 'Read [docs](site "Run `foo() ' + 'a'.repeat(600) + '`") now.';
    expect(previewLine(text)).toBe("Read docs now.");
    expect(previewLine(text)).toBe(clipPreview(flattenMarkdown(text)));
  });

  it("keeps parity when a long line hides almost all its text or a delimiter crosses the prefix", () => {
    const long = "🧭正文".repeat(10_000);
    const cases = [
      "[link](" + long + ") next",
      "![alt](" + long + ") **after**",
      "[long label " + long + "](url)",
      "`*literal* " + long + "` tail",
      "__" + long + "__",
      "~~" + long + "~~",
      "<br title='" + long + "'>after",
      "abc" + " ".repeat(5_000) + "def",
      "---".repeat(1_000) + "\nThe report",
      "```\n**" + long + "**\n```",
      "## Summary\r\n" + long,
    ];
    for (const text of cases) {
      expect(previewLine(text)).toBe(clipPreview(flattenMarkdown(text)));
    }
  });
});
