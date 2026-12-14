// @vitest-environment node
import { describe, expect, it } from "vitest";
import cases from "./sessionMarkCases.json";
import vocab from "./sessionMarkVocab.json";
import { MARK_ICON_SHAPES, markIconUrl } from "./sessionMarkIcons";
import {
  DEFAULT_GLYPH,
  MARK_COLORS,
  MARK_COLOR_HEX,
  commonMarks,
  draftGlyph,
  draftOf,
  markKey,
  markOfDraft,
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

describe("markIconUrl", () => {
  const svgOf = (url: string) => {
    const match = /^url\("data:image\/svg\+xml,([^"]*)"\)$/.exec(url);
    expect(match, url.slice(0, 60)).not.toBeNull();
    return decodeURIComponent(match![1]);
  };

  it("carries every icon as a data URL of a one-path SVG with the icon's own view box", () => {
    for (const [name, shape] of Object.entries(MARK_ICON_SHAPES)) {
      expect(svgOf(markIconUrl(name)), name).toBe(
        `<svg xmlns="http://www.w3.org/2000/svg" viewBox="${shape.viewBox}"><path d="${shape.d}"/></svg>`,
      );
    }
  });

  it("draws the plain dot for a name without an icon, also for names of Object's own members", () => {
    for (const name of ["nope", "", "toString", "__proto__", "constructor"]) {
      expect(markIconUrl(name), name).toBe(markIconUrl("circle"));
    }
  });

  it("hands out one string per icon", () => {
    expect(markIconUrl("fire")).toBe(markIconUrl("fire"));
    expect(markIconUrl("fire")).not.toBe(markIconUrl("rocket"));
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

describe("a draft of a mark", () => {
  it("starts from the mark a session has, or from a suggested colour that is not yet a choice", () => {
    expect(draftOf({ glyph: "F", color: "blue", label: "前端" }, "red")).toEqual({ glyph: "F", color: "blue", colorTouched: true, label: "前端" });
    expect(draftOf(null, "teal")).toEqual({ glyph: "", color: "teal", colorTouched: false, label: "" });
  });

  it("is no mark until something was typed or picked", () => {
    expect(markOfDraft(draftOf(null, "teal"))).toBeNull();
    expect(markOfDraft({ glyph: "", color: "teal", colorTouched: false, label: "   " })).toBeNull();
  });

  it("is a plain dot when only a colour was picked, and takes its face from the label when no glyph was typed", () => {
    expect(markOfDraft({ glyph: "", color: "teal", colorTouched: true, label: "" })).toEqual({ glyph: DEFAULT_GLYPH, color: "teal", label: "" });
    expect(markOfDraft({ glyph: "", color: "teal", colorTouched: false, label: " iOS   发版 " })).toEqual({ glyph: "I", color: "teal", label: "iOS 发版" });
    expect(markOfDraft({ glyph: "i:rocket", color: "red", colorTouched: true, label: "" })).toEqual({ glyph: "i:rocket", color: "red", label: "" });
  });

  it("keeps a label that is too long as typed, for the save to refuse", () => {
    const long = "x".repeat(12);
    expect(markOfDraft({ glyph: "A", color: "red", colorTouched: true, label: long })?.label).toBe(long);
  });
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
