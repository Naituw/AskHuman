import type { InboxLayout } from "./usePopupCore";
import type { PreviewLayout } from "./useAttachmentPreview";

/** The divider between the answer and a preview beside it, in CSS pixels. */
const DIVIDER = 6;

type Columns = Pick<InboxLayout, "mainWidth" | "previewWidth" | "overlay">;

/** The preview takes columns of its own, as opposed to floating over the window as a drawer or being closed. */
const beside = (layout: Columns) => layout.previewWidth > 0 && !layout.overlay;

/** How the preview sits in the layout the window has: beside the answer, over it as a drawer, or not at all. */
export function previewSide(layout: Pick<InboxLayout, "previewWidth" | "limited" | "overlay"> | null | undefined): PreviewLayout["side"] {
  if (!layout || layout.previewWidth <= 0) return "closed";
  return layout.overlay ? "overlay" : layout.limited ? "inside" : "right";
}

/** What the page lays out for the preview, from a layout the window published. */
export function previewLayoutOf(layout: InboxLayout): PreviewLayout {
  return {
    revision: layout.revision, mainWidth: layout.mainWidth, mainHeight: layout.mainHeight,
    side: previewSide(layout), ...(layout.overlay ? { previewWidth: layout.previewWidth } : {}),
  };
}

/** The width of the answer body: its own column, plus the divider and the preview when that sits beside it. */
export function bodyWidthOf(layout: Columns) {
  return layout.mainWidth + (beside(layout) ? DIVIDER + layout.previewWidth : 0);
}

/**
 * The widths of the answer and the preview a responsive window has actually used, from what the page measured of its body
 * and its answer column (either may be missing: the layout's own widths stand in). A drawer is not a column, so the
 * answer is the whole body and the drawer keeps its width.
 */
export function usedWidths(layout: Columns, measured: { body?: number; main?: number }) {
  const body = measured.body || bodyWidthOf(layout);
  const mainWidth = measured.main || (beside(layout) ? layout.mainWidth : body);
  const previewWidth = layout.previewWidth > 0
    ? layout.overlay ? layout.previewWidth : Math.max(1, body - mainWidth - DIVIDER)
    : 0;
  return { mainWidth, previewWidth };
}

/**
 * Where the divider is, measured from the answer's left edge: the answer's width beside a preview, and the left edge
 * of the drawer when the preview floats (negative when the drawer reaches over the Sidebar).
 */
export function dividerAt(layout: Pick<PreviewLayout, "side" | "mainWidth" | "previewWidth">) {
  return layout.side === "overlay" ? layout.mainWidth - (layout.previewWidth ?? 0) : layout.mainWidth;
}
