import { describe, expect, it } from "vitest";
import { bodyWidthOf, dividerAt, previewLayoutOf, previewSide, usedWidths } from "./inboxPreviewLayout";
import type { InboxLayout } from "./usePopupCore";

const layout = (over: Partial<InboxLayout> = {}): InboxLayout => ({
  revision: 3, sidebarWidth: 240, mainWidth: 560, mainHeight: 620, previewWidth: 700, limited: false,
  frame: { width: 1512, height: 620 }, ...over,
});
/** A window 806 wide whose preview floats over it: the answer keeps its column and the drawer leaves 160. */
const drawer = layout({ previewWidth: 646, limited: true, overlay: true, frame: { width: 806, height: 620 } });

describe("how the preview sits in a layout", () => {
  it("is closed, beside the answer, squeezed in the window, or a drawer", () => {
    expect(previewSide(null)).toBe("closed");
    expect(previewSide(layout({ previewWidth: 0 }))).toBe("closed");
    expect(previewSide(layout())).toBe("right");
    expect(previewSide(layout({ limited: true }))).toBe("inside");
    expect(previewSide(drawer)).toBe("overlay");
    // A preview that has no width is closed whatever else the layout says.
    expect(previewSide({ ...drawer, previewWidth: 0 })).toBe("closed");
  });

  it("carries the drawer's width, and only the drawer's", () => {
    expect(previewLayoutOf(drawer)).toEqual({ revision: 3, mainWidth: 560, mainHeight: 620, side: "overlay", previewWidth: 646 });
    expect(previewLayoutOf(layout())).toEqual({ revision: 3, mainWidth: 560, mainHeight: 620, side: "right" });
  });
});

describe("the width of the answer body", () => {
  it("adds the divider and the preview only when the preview has columns of its own", () => {
    expect(bodyWidthOf(layout())).toBe(560 + 6 + 700);
    expect(bodyWidthOf(layout({ previewWidth: 0 }))).toBe(560);
    expect(bodyWidthOf(drawer)).toBe(560);
  });

  it("is what a responsive window used once the page pins it", () => {
    // Beside the answer, what the body has beyond the answer and the divider is the preview.
    expect(usedWidths(layout(), { body: 1266, main: 560 })).toEqual({ mainWidth: 560, previewWidth: 700 });
    expect(usedWidths(layout(), { body: 1200, main: 500 })).toEqual({ mainWidth: 500, previewWidth: 694 });
    // Nothing measured: the layout's own widths stand in.
    expect(usedWidths(layout(), {})).toEqual({ mainWidth: 560, previewWidth: 700 });
    expect(usedWidths(layout({ previewWidth: 0 }), { body: 600 })).toEqual({ mainWidth: 600, previewWidth: 0 });
    // A drawer is no column: the answer is the whole body and the drawer keeps its width.
    expect(usedWidths(drawer, { body: 560, main: 560 })).toEqual({ mainWidth: 560, previewWidth: 646 });
    expect(usedWidths(drawer, { body: 600, main: 600 })).toEqual({ mainWidth: 600, previewWidth: 646 });
    expect(usedWidths(drawer, {})).toEqual({ mainWidth: 560, previewWidth: 646 });
  });
});

describe("where the divider is", () => {
  it("ends the answer beside a preview and is the drawer's left edge on a drawer", () => {
    expect(dividerAt({ side: "right", mainWidth: 560 })).toBe(560);
    expect(dividerAt({ side: "inside", mainWidth: 360 })).toBe(360);
    expect(dividerAt({ side: "overlay", mainWidth: 560, previewWidth: 400 })).toBe(160);
    // A drawer wider than the answer reaches over the Sidebar: its edge is left of the answer's.
    expect(dividerAt({ side: "overlay", mainWidth: 560, previewWidth: 646 })).toBe(-86);
  });
});
