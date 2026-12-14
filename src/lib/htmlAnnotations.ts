import annotatorScriptRaw from "./htmlAnnotatorScript.js?raw";

export type HtmlAnnotationTool = "browse" | "element" | "area" | "text";

export interface HtmlRect {
  x: number;
  y: number;
  w: number;
  h: number;
}

export interface HtmlAnchorRect {
  left: number;
  top: number;
  width: number;
  height: number;
}

export interface HtmlViewport {
  width: number;
  height: number;
}

export interface HtmlAreaElement {
  label: string;
  selector: string;
}

export type HtmlAnnotationKind =
  | {
      kind: "element";
      label: string;
      selector: string;
      htmlSnippet?: string;
      bbox: HtmlRect;
    }
  | {
      kind: "area";
      bbox: HtmlRect;
      container?: string;
      elements: HtmlAreaElement[];
      totalElements: number;
    }
  | {
      kind: "text";
      quote: string;
      prefix?: string;
      suffix?: string;
      label: string;
      selector: string;
      bbox?: HtmlRect;
    };

export type HtmlAnnotationEntry = HtmlAnnotationKind & {
  number: number;
  note?: string;
};

export interface SandboxRenderEntry {
  id: string;
  number: number;
  kind: "element" | "area" | "text";
  selector?: string;
  bbox?: HtmlRect;
  quote?: string;
  prefix?: string;
  suffix?: string;
}

export interface SandboxDraftHighlight {
  kind: "element" | "area" | "text";
  bbox: HtmlRect;
}

export type HtmlTextPick = Extract<HtmlSandboxAnnotatorMessage, { type: "pickText" }>;

export type HtmlSandboxAnnotatorMessage =
  | { type: "selection"; anchorRect: HtmlAnchorRect | null }
  | {
      type: "ready";
      viewport: HtmlViewport;
      scrollHeight: number;
    }
  | {
      type: "pickElement";
      label: string;
      selector: string;
      htmlSnippet?: string;
      bbox: HtmlRect;
      anchorRect: HtmlAnchorRect;
      viewport: HtmlViewport;
    }
  | {
      type: "pickArea";
      bbox: HtmlRect;
      container?: string;
      elements: HtmlAreaElement[];
      totalElements: number;
      anchorRect: HtmlAnchorRect;
      viewport: HtmlViewport;
    }
  | {
      type: "pickText";
      quote: string;
      prefix?: string;
      suffix?: string;
      label: string;
      selector: string;
      bbox: HtmlRect;
      anchorRect: HtmlAnchorRect;
      viewport: HtmlViewport;
    }
  | {
      type: "badgeClick";
      id: string;
      anchorRect: HtmlAnchorRect;
    }
  | {
      type: "scroll";
      scrollX: number;
      scrollY: number;
      activeAnchorRect: HtmlAnchorRect | null;
    }
  | {
      type: "hint";
      code: "non_selectable_canvas" | "button_text_fallback";
      fallbackPayload?: {
        quote: string;
        label: string;
        selector: string;
        bbox: HtmlRect;
        anchorRect: HtmlAnchorRect;
        viewport: HtmlViewport;
      };
    };

/**
 * Returns the shared zero-dependency annotator script source wrapped inside an IIFE that binds
 * the per-render nonce and postMessage transport inside a private closure before author scripts run.
 */
export function buildAnnotatorBootstrap(nonce: string, selectionOnly = false): string {
  const safeNonce = JSON.stringify(nonce);
  return `(function () {
  "use strict";
  ${annotatorScriptRaw}
  var post = window.parent && window.parent !== window
    ? function (msg) { window.parent.postMessage(msg, "*"); }
    : function () {};
  initAskHumanHtmlAnnotator({ nonce: ${safeNonce}, post: post, isIos: false, selectionOnly: ${selectionOnly} });
})();`;
}

function parseRect(raw: unknown): HtmlRect | null {
  if (!raw || typeof raw !== "object") return null;
  const r = raw as Record<string, unknown>;
  if (
    typeof r.x !== "number" ||
    typeof r.y !== "number" ||
    typeof r.w !== "number" ||
    typeof r.h !== "number"
  ) {
    return null;
  }
  if (!Number.isFinite(r.x) || !Number.isFinite(r.y) || !Number.isFinite(r.w) || !Number.isFinite(r.h)) {
    return null;
  }
  if (r.w <= 0 || r.h <= 0) return null;
  return {
    x: Math.round(r.x),
    y: Math.round(r.y),
    w: Math.max(1, Math.round(r.w)),
    h: Math.max(1, Math.round(r.h)),
  };
}

function parseAnchorRect(raw: unknown): HtmlAnchorRect | null {
  if (!raw || typeof raw !== "object") return null;
  const r = raw as Record<string, unknown>;
  if (
    typeof r.left !== "number" ||
    typeof r.top !== "number" ||
    typeof r.width !== "number" ||
    typeof r.height !== "number"
  ) {
    return null;
  }
  if (
    !Number.isFinite(r.left) ||
    !Number.isFinite(r.top) ||
    !Number.isFinite(r.width) ||
    !Number.isFinite(r.height)
  ) {
    return null;
  }
  return {
    left: Math.round(r.left),
    top: Math.round(r.top),
    width: Math.max(1, Math.round(r.width)),
    height: Math.max(1, Math.round(r.height)),
  };
}

function parseViewport(raw: unknown): HtmlViewport {
  if (raw && typeof raw === "object") {
    const v = raw as Record<string, unknown>;
    if (
      typeof v.width === "number" &&
      typeof v.height === "number" &&
      Number.isFinite(v.width) &&
      Number.isFinite(v.height) &&
      v.width > 0 &&
      v.height > 0
    ) {
      return { width: Math.round(v.width), height: Math.round(v.height) };
    }
  }
  return { width: 640, height: 480 };
}

export function parseAnnotatorSandboxMessage(
  data: unknown,
  expectedNonce: string,
): HtmlSandboxAnnotatorMessage | null {
  if (!expectedNonce || !data || typeof data !== "object") return null;
  const record = data as Record<string, unknown>;
  if (record.nonce !== expectedNonce) return null;

  if (record.type === "ah-html-selection-state") {
    return { type: "selection", anchorRect: record.hasSelection === true ? parseAnchorRect(record.anchorRect) : null };
  }
  if (record.type === "ah-html-ready") {
    return {
      type: "ready",
      viewport: parseViewport(record.viewport),
      scrollHeight:
        typeof record.scrollHeight === "number" && Number.isFinite(record.scrollHeight)
          ? Math.max(0, Math.round(record.scrollHeight))
          : 0,
    };
  }

  if (record.type === "ah-html-pick-element") {
    const bbox = parseRect(record.bbox);
    const anchorRect = parseAnchorRect(record.anchorRect);
    if (!bbox || !anchorRect || typeof record.label !== "string" || typeof record.selector !== "string") {
      return null;
    }
    return {
      type: "pickElement",
      label: record.label,
      selector: record.selector,
      htmlSnippet: typeof record.htmlSnippet === "string" && record.htmlSnippet ? record.htmlSnippet : undefined,
      bbox,
      anchorRect,
      viewport: parseViewport(record.viewport),
    };
  }

  if (record.type === "ah-html-pick-area") {
    const bbox = parseRect(record.bbox);
    const anchorRect = parseAnchorRect(record.anchorRect);
    if (!bbox || !anchorRect) return null;
    const rawEls = Array.isArray(record.elements) ? record.elements : [];
    const elements: HtmlAreaElement[] = [];
    for (const item of rawEls) {
      if (
        item &&
        typeof item === "object" &&
        typeof (item as Record<string, unknown>).label === "string" &&
        typeof (item as Record<string, unknown>).selector === "string"
      ) {
        elements.push({
          label: (item as Record<string, unknown>).label as string,
          selector: (item as Record<string, unknown>).selector as string,
        });
      }
      if (elements.length >= 5) break;
    }
    const totalElements =
      typeof record.totalElements === "number" && Number.isFinite(record.totalElements)
        ? Math.max(elements.length, Math.round(record.totalElements))
        : elements.length;
    return {
      type: "pickArea",
      bbox,
      container: typeof record.container === "string" && record.container ? record.container : undefined,
      elements,
      totalElements,
      anchorRect,
      viewport: parseViewport(record.viewport),
    };
  }

  if (record.type === "ah-html-pick-text") {
    const bbox = parseRect(record.bbox);
    const anchorRect = parseAnchorRect(record.anchorRect);
    if (
      !bbox ||
      !anchorRect ||
      typeof record.quote !== "string" ||
      !record.quote.trim() ||
      typeof record.label !== "string" ||
      typeof record.selector !== "string"
    ) {
      return null;
    }
    return {
      type: "pickText",
      quote: record.quote,
      prefix: typeof record.prefix === "string" && record.prefix ? record.prefix : undefined,
      suffix: typeof record.suffix === "string" && record.suffix ? record.suffix : undefined,
      label: record.label,
      selector: record.selector,
      bbox,
      anchorRect,
      viewport: parseViewport(record.viewport),
    };
  }

  if (record.type === "ah-html-badge-click") {
    const anchorRect = parseAnchorRect(record.anchorRect);
    if (!anchorRect || typeof record.id !== "string") return null;
    return { type: "badgeClick", id: record.id, anchorRect };
  }

  if (record.type === "ah-html-scroll") {
    return {
      type: "scroll",
      scrollX: typeof record.scrollX === "number" ? Math.round(record.scrollX) : 0,
      scrollY: typeof record.scrollY === "number" ? Math.round(record.scrollY) : 0,
      activeAnchorRect: parseAnchorRect(record.activeAnchorRect),
    };
  }

  if (record.type === "ah-html-hint") {
    if (record.code !== "non_selectable_canvas" && record.code !== "button_text_fallback") {
      return null;
    }
    let fallbackPayload: Extract<HtmlSandboxAnnotatorMessage, { type: "hint" }>["fallbackPayload"];
    if (record.fallbackPayload && typeof record.fallbackPayload === "object") {
      const fp = record.fallbackPayload as Record<string, unknown>;
      const bbox = parseRect(fp.bbox);
      const anchorRect = parseAnchorRect(fp.anchorRect);
      if (
        bbox &&
        anchorRect &&
        typeof fp.quote === "string" &&
        typeof fp.label === "string" &&
        typeof fp.selector === "string"
      ) {
        fallbackPayload = {
          quote: fp.quote,
          label: fp.label,
          selector: fp.selector,
          bbox,
          anchorRect,
          viewport: parseViewport(fp.viewport),
        };
      }
    }
    return {
      type: "hint",
      code: record.code,
      fallbackPayload,
    };
  }

  return null;
}

/**
 * Counts and summarizes HTML entry titles for UI chips and the bottom Annotations drawer.
 */
export function summarizeHtmlEntry(entry: HtmlAnnotationEntry): {
  title: string;
  subtitle?: string;
} {
  if (entry.kind === "element") {
    return {
      title: entry.label,
      subtitle: entry.selector,
    };
  }
  if (entry.kind === "area") {
    if (entry.elements.length === 0) {
      return {
        title: `Area (${entry.bbox.w}×${entry.bbox.h})`,
        subtitle: entry.container,
      };
    }
    const names = entry.elements.slice(0, 3).map((e) => e.label).join(", ");
    const extra = entry.totalElements > 3 ? ` +${entry.totalElements - 3}` : "";
    return {
      title: `Area (${entry.totalElements}): ${names}${extra}`,
      subtitle: entry.container,
    };
  }
  return {
    title: `"${entry.quote}"`,
    subtitle: entry.selector,
  };
}
