// @vitest-environment node
import { ref } from "vue";
import { describe, expect, it } from "vitest";
import { useAttachmentAnnotations } from "./useAttachmentAnnotations";

describe("useAttachmentAnnotations", () => {
  it("supports image marks with continuous renumbering, undo, empty notes, and reply-image index shifting", () => {
    const ctrl = useAttachmentAnnotations({ enabled: ref(true) });
    const t0 = { kind: "replyImage" as const, questionIndex: 0, imageIndex: 0, filename: "a.png" };
    const t1 = { kind: "replyImage" as const, questionIndex: 0, imageIndex: 1, filename: "b.png" };

    const m1 = ctrl.addImageMark(t0, { kind: "box", x: 0.1, y: 0.1, w: 0.3, h: 0.3 }, "first");
    const m2 = ctrl.addImageMark(t0, { kind: "pin", x: 0.5, y: 0.5 });
    const m3 = ctrl.addImageMark(t0, { kind: "arrow", x1: 0.1, y1: 0.2, x2: 0.7, y2: 0.8 }, "third");
    expect(m1?.number).toBe(1);
    expect(m2?.number).toBe(2);
    expect(m2?.note).toBeUndefined();
    expect(m3?.number).toBe(3);

    // Delete middle mark -> remaining marks continuously renumber 1..2.
    ctrl.removeImageMark(t0, m2!.id);
    expect(ctrl.marksForTarget(t0).map((m) => [m.number, m.note])).toEqual([
      [1, "first"],
      [2, "third"],
    ]);

    // Undo restores the deleted mark.
    expect(ctrl.undoImageMark(t0)).toBe(true);
    expect(ctrl.marksForTarget(t0).map((m) => m.number)).toEqual([1, 2, 3]);

    // Mark on second reply image shifts down to index 0 when image 0 is removed.
    ctrl.addImageMark(t1, { kind: "pin", x: 0.4, y: 0.6 }, "keep me");
    expect(ctrl.countForReplyImage(0, 1)).toBe(1);
    ctrl.onReplyImageRemoved(0, 0);
    expect(ctrl.countForReplyImage(0, 1)).toBe(0);
    expect(ctrl.countForReplyImage(0, 0)).toBe(1);
    const serialized = ctrl.serialize();
    expect(serialized).toHaveLength(1);
    expect(serialized[0].kind).toBe("image");
    expect(serialized[0].target).toMatchObject({ kind: "replyImage", questionIndex: 0, imageIndex: 0 });
  });

  it("enforces per-target 50 and total 300 quotas and round-trips through restoreFromGroups", () => {
    const msgCount = ref(298);
    const ctrl = useAttachmentAnnotations({
      enabled: ref(true),
      messageAnnotationCount: () => msgCount.value,
    });
    const doc = { kind: "attachment" as const, index: 0, path: "/docs/a.md", name: "a.md" };
    expect(ctrl.addTextNote({ target: doc, viewMode: "rendered", quote: "q1", note: "n1", heading: "## A" })).not.toBeNull();
    expect(ctrl.addTextNote({ target: doc, viewMode: "raw", quote: "q2", note: "n2", lineStart: 4, lineEnd: 5 })).not.toBeNull();
    // 298 + 2 == 300 -> 3rd rejected.
    expect(ctrl.addTextNote({ target: doc, viewMode: "raw", quote: "q3", note: "n3" })).toBeNull();

    const payload = ctrl.serialize();
    const restored = useAttachmentAnnotations({ enabled: ref(true) });
    expect(restored.restoreFromGroups(payload)).toBe(2);
    expect(restored.countForAttachment(0, "/docs/a.md")).toBe(2);
    expect(restored.drawerGroups.value[0].textNotes[0].viewMode).toBe("rendered");
    expect(restored.drawerGroups.value[0].textNotes[1].lineStart).toBe(4);
  });

  it("supports HTML element/area/text annotations, empty-note rules, renumbering, and inlineHtml serialization", () => {
    const ctrl = useAttachmentAnnotations({ enabled: ref(true) });
    const inlineTarget = { kind: "inlineHtml" as const, blockIndex: 0, label: "Pricing" };
    const vp = { width: 720, height: 540 };

    // Element allows empty note.
    const el = ctrl.addHtmlEntry(
      inlineTarget,
      {
        kind: "element",
        label: 'button "Upgrade"',
        selector: "main > button#upgrade",
        htmlSnippet: '<button id="upgrade">Upgrade</button>',
        bbox: { x: 20, y: 40, w: 120, h: 36 },
      },
      vp,
      "",
    );
    expect(el?.number).toBe(1);
    expect(el?.note).toBeUndefined();

    // Text rejects empty note.
    expect(
      ctrl.addHtmlEntry(
        inlineTarget,
        {
          kind: "text",
          quote: "billed annually",
          label: "p.note",
          selector: "footer > p.note",
        },
        vp,
        "   ",
      ),
    ).toBeNull();

    // Area succeeds as #2 and removing #1 renumbers #2 -> #1.
    const area = ctrl.addHtmlEntry(
      inlineTarget,
      {
        kind: "area",
        bbox: { x: 10, y: 10, w: 200, h: 120 },
        container: "section.pricing",
        elements: [{ label: 'h3 "Pro"', selector: "div.card > h3" }],
        totalElements: 1,
      },
      vp,
      "Add padding",
    );
    expect(area?.number).toBe(2);
    expect(ctrl.countForInlineHtml(0)).toBe(2);

    ctrl.removeHtmlEntry(inlineTarget, el!.id);
    expect(ctrl.htmlEntriesForTarget(inlineTarget).map((e) => e.number)).toEqual([1]);

    const wire = ctrl.serialize();
    expect(wire).toHaveLength(1);
    expect(wire[0].kind).toBe("html");
    const restored = useAttachmentAnnotations({ enabled: ref(true) });
    expect(restored.restoreFromGroups(wire)).toBe(1);
    expect(restored.countForInlineHtml(0)).toBe(1);
    expect(restored.drawerGroups.value[0].kind).toBe("html");
    expect(restored.drawerGroups.value[0].htmlEntries[0].note).toBe("Add padding");
  });
});
