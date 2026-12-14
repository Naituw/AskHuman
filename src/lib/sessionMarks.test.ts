// @vitest-environment node
import { describe, expect, it } from "vitest";
import cases from "./sessionMarkCases.json";
import vocab from "./sessionMarkVocab.json";
import { MARK_ICON_SHAPES } from "./sessionMarkIcons";
import {
  DEFAULT_GLYPH,
  MARK_COLORS,
  MARK_COLOR_HEX,
  commonMarks,
  draftGlyph,
  markKey,
  nextFreeColor,
  normalizeGlyph,
  normalizeLabel,
  type StoredSessionMark,
} from "./sessionMarks";

describe("the shared glyph and label cases", () => {
  // The daemon answers the same cases (`agents::session_marks::tests`), so both sides accept the same marks.
  it.each(cases.glyph)("glyph %j", ({ input, expect: expected }) => {
    expect(normalizeGlyph(input)).toBe(expected);
  });
  it.each(cases.label)("label %j", ({ input, expect: expected }) => {
    expect(normalizeLabel(input)).toBe(expected);
  });
});

describe("the vocabulary", () => {
  it("has a fill for every colour id and a shape for every icon", () => {
    expect(Object.keys(MARK_COLOR_HEX).sort()).toEqual([...MARK_COLORS].sort());
    expect(Object.keys(MARK_ICON_SHAPES).sort()).toEqual([...vocab.icons].sort());
  });

  it("gives every icon a square view box that holds its path", () => {
    for (const [name, shape] of Object.entries(MARK_ICON_SHAPES)) {
      const [, , width, height] = shape.viewBox.split(" ").map(Number);
      expect(width, name).toBeGreaterThan(0);
      expect(width, name).toBeCloseTo(height, 1);
      expect(shape.d, name).toMatch(/^[Mm]/);
    }
  });
});

describe("markKey", () => {
  it("joins the Agent and the trimmed session id", () => {
    expect(markKey("claude", " abc ")).toBe("claude:abc");
  });
});

describe("draftGlyph", () => {
  it("prefers the typed glyph, then the label's first character, then the plain dot", () => {
    expect(draftGlyph("f", "前端")).toBe("F");
    expect(draftGlyph("", "前端")).toBe("前");
    expect(draftGlyph("", "")).toBe(DEFAULT_GLYPH);
    expect(draftGlyph("", "🚀")).toBe(DEFAULT_GLYPH);
    expect(draftGlyph("😀", "前端")).toBe("前");
  });
});

const stored = (glyph: string, color: StoredSessionMark["color"], label: string, updatedAtMs: number): StoredSessionMark => ({
  glyph,
  color,
  label,
  updatedAtMs,
});

describe("commonMarks", () => {
  const marks = {
    "claude:a": stored("F", "blue", "前端", 10),
    "claude:b": stored("F", "blue", "前端", 30),
    "codex:c": stored("B", "green", "后端", 40),
    "cursor:d": stored("D", "gold", "文档", 20),
    "cursor:e": stored("E", "red", "", 50),
  };

  it("lists the marks in use, the most used first and the newest first among equals", () => {
    expect(commonMarks(marks).map((mark) => mark.glyph)).toEqual(["F", "E", "B", "D"]);
  });

  it("leaves out the mark being edited and respects the limit", () => {
    expect(commonMarks(marks, { glyph: "F", color: "blue", label: "前端" }).map((mark) => mark.glyph)).toEqual(["E", "B", "D"]);
    expect(commonMarks(marks, null, 2)).toHaveLength(2);
  });
});

describe("nextFreeColor", () => {
  it("starts with the first colour and moves on to one that is not used", () => {
    expect(nextFreeColor({})).toBe("red");
    expect(nextFreeColor({ "claude:a": stored("A", "red", "", 1), "claude:b": stored("B", "orange", "", 2) })).toBe("gold");
  });

  it("takes the least used colour when all are taken", () => {
    const every: Record<string, StoredSessionMark> = {};
    MARK_COLORS.forEach((color, index) => {
      every[`claude:${index}`] = stored("A", color, "", index);
    });
    every["claude:extra"] = stored("A", "red", "", 99);
    expect(nextFreeColor(every)).toBe("orange");
  });
});
