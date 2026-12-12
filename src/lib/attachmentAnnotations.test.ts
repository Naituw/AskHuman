// @vitest-environment node
import { describe, expect, it } from "vitest";
import {
  computeRawLineRange,
  formatAttachmentGroupsPlainText,
  formatTextLocation,
  isValidGeometry,
  renumberMarks,
  targetKey,
  targetLabel,
} from "./attachmentAnnotations";
import type { AttachmentAnnotationGroup } from "./types";

describe("attachmentAnnotations helpers", () => {
  it("computes 1-based line ranges accurately for raw source text", () => {
    const src = "line 1\nline 2\nline 3\nline 4";
    expect(computeRawLineRange(src, 0, 6)).toEqual({ lineStart: 1, lineEnd: 1 });
    expect(computeRawLineRange(src, 7, 13)).toEqual({ lineStart: 2, lineEnd: 2 });
    expect(computeRawLineRange(src, 7, 20)).toEqual({ lineStart: 2, lineEnd: 3 });
    // Trailing newline at endOffset does not spill onto the next line.
    expect(computeRawLineRange(src, 7, 14)).toEqual({ lineStart: 2, lineEnd: 2 });
  });

  it("formats text locations for line ranges, headings, and diff sides", () => {
    expect(formatTextLocation({ lineStart: 42, lineEnd: 45 })).toBe("L42-L45");
    expect(formatTextLocation({ lineStart: 12, lineEnd: 12 })).toBe("L12");
    expect(formatTextLocation({ heading: "## 3.2 Timeout" })).toBe("## 3.2 Timeout");
    expect(formatTextLocation({ lineStart: 18, lineEnd: 20, diffSide: "new" })).toBe("new L18-L20");
    expect(formatTextLocation({})).toBeNull();
  });

  it("validates image geometries and renumbers marks continuously", () => {
    expect(isValidGeometry({ kind: "box", x: 0.1, y: 0.1, w: 0.2, h: 0.2 })).toBe(true);
    expect(isValidGeometry({ kind: "box", x: 0.1, y: 0.1, w: 0, h: 0.2 })).toBe(false);
    expect(isValidGeometry({ kind: "arrow", x1: 0.2, y1: 0.2, x2: 0.2, y2: 0.2 })).toBe(false);
    expect(isValidGeometry({ kind: "arrow", x1: 0.2, y1: 0.2, x2: 0.6, y2: 0.5 })).toBe(true);
    expect(isValidGeometry({ kind: "pin", x: 0.5, y: 0.5 })).toBe(true);

    const renumbered = renumberMarks([
      { id: "a", number: 2 },
      { id: "b", number: 5 },
    ]);
    expect(renumbered.map((m) => m.number)).toEqual([1, 2]);
  });

  it("derives stable keys, labels, and plain-text summaries", () => {
    const t1 = { kind: "attachment" as const, index: 0, path: "/a/b/design.md", name: "design.md" };
    const t2 = { kind: "replyImage" as const, questionIndex: 1, imageIndex: 0, filename: "shot.png" };
    expect(targetKey(t1)).toBe("att:path:/a/b/design.md");
    expect(targetLabel(t1)).toBe("design.md");
    expect(targetKey(t2)).toBe("reply:1:0");
    expect(targetLabel(t2)).toBe("shot.png");

    const groups: AttachmentAnnotationGroup[] = [
      {
        kind: "text",
        target: t1,
        entries: [{ quote: "timeout 60s", note: "make 30s", lineStart: 10, lineEnd: 12 }],
      },
      {
        kind: "image",
        target: t2,
        annotatedPath: "/tmp/askhuman/r1/annotated/shot-1-annotated.png",
        marks: [
          { number: 1, geometry: { kind: "pin", x: 0.5, y: 0.5 }, note: "align here" },
          { number: 2, geometry: { kind: "box", x: 0.1, y: 0.1, w: 0.2, h: 0.2 } },
        ],
      },
    ];
    const plain = formatAttachmentGroupsPlainText(groups);
    expect(plain).toContain("# /a/b/design.md (L10-L12)\n> timeout 60s\nmake 30s");
    expect(plain).toContain("# /tmp/askhuman/r1/annotated/shot-1-annotated.png\n[1] pin\nalign here\n\n[2] box");
  });
});
