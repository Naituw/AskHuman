// @vitest-environment node
import { describe, expect, it } from "vitest";
import fixtureFile from "../../ios/Fixtures/wire-v1/inline_ref_keys.json";
import { normalizeInlineHref } from "./inlineRef";

interface FixtureCase {
  raw: string;
  canonical: string;
  ref_key: string;
  line_range: { start: number; end: number } | null;
}

describe("inlineRef", () => {
  it("matches every case in ios/Fixtures/wire-v1/inline_ref_keys.json", () => {
    const fixture = fixtureFile as { cases: FixtureCase[] };
    expect(fixture.cases.length).toBeGreaterThan(0);

    for (const c of fixture.cases) {
      const normalized = normalizeInlineHref(c.raw);
      expect(normalized, `expected non-null for ${c.raw}`).not.toBeNull();
      expect(normalized!.canonical).toBe(c.canonical);
      expect(normalized!.refKey).toBe(c.ref_key);
      expect(normalized!.lineRange).toEqual(c.line_range);
    }
  });

  it("returns null for empty or hash-only strings", () => {
    expect(normalizeInlineHref("")).toBeNull();
    expect(normalizeInlineHref("   ")).toBeNull();
    expect(normalizeInlineHref("#L10")).toBeNull();
  });
});
