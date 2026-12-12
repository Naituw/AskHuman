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
});
