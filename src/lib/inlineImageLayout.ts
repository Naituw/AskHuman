// Shared layout and decoding helpers for remote inline & history thumbnail images.
// Keeps JPEG budget downscale steps (240 / 200 / 160 / 120px) strictly decoupled from visual layout size.

export const INLINE_IMAGE_MAX_WIDTH = 240;
export const INLINE_IMAGE_MAX_HEIGHT = 200;
export const INLINE_IMAGE_MIN_SCALE_EDGE = 64;

export interface DisplayBox {
  w: number;
  h: number;
}

/**
 * Compute a consistent CSS display box from decoded pixel dimensions.
 * Genuine small icons (< 64px on both edges) stay at their natural pixel size.
 * Larger images scale proportionally to touch the (maxW x maxH) bounding box so a
 * byte-budget stepped-down thumbnail (e.g. 160px) aligns identically with a 240px thumbnail
 * of the same aspect ratio, and upgrading in place to full resolution causes 0px shift.
 */
export function fitDisplayBox(
  natW: number,
  natH: number,
  maxW = INLINE_IMAGE_MAX_WIDTH,
  maxH = INLINE_IMAGE_MAX_HEIGHT,
): DisplayBox {
  const w = Math.max(1, Math.round(natW));
  const h = Math.max(1, Math.round(natH));
  if (Math.max(w, h) < INLINE_IMAGE_MIN_SCALE_EDGE) {
    return { w, h };
  }
  const ar = w / h;
  if (ar >= maxW / maxH) {
    return { w: maxW, h: Math.max(1, Math.round(maxW / ar)) };
  }
  return { w: Math.max(1, Math.round(maxH * ar)), h: maxH };
}

/** Normalize an unpadded base64url or standard base64 JPEG thumbnail to a `data:` URL. */
export function remoteThumbDataUrl(thumb: string | null | undefined): string {
  const raw = thumb?.trim();
  if (!raw) return "";
  if (raw.startsWith("data:")) return raw;
  const std = raw.replace(/-/g, "+").replace(/_/g, "/");
  const pad = (4 - (std.length % 4)) % 4;
  return `data:image/jpeg;base64,${std}${"=".repeat(pad)}`;
}

/** Decode base64/base64url/data-URL JPEG payload bytes to inspect SOF pixel dimensions synchronously. */
export function parseJpegDimensionsFromThumb(thumb: string | null | undefined): DisplayBox | null {
  const raw = thumb?.trim();
  if (!raw) return null;
  let b64 = raw;
  if (b64.startsWith("data:")) {
    const comma = b64.indexOf(",");
    if (comma < 0) return null;
    b64 = b64.slice(comma + 1);
  }
  const std = b64.replace(/-/g, "+").replace(/_/g, "/");
  const pad = (4 - (std.length % 4)) % 4;
  let binary: string;
  try {
    binary = atob(std + "=".repeat(pad));
  } catch {
    return null;
  }
  const len = binary.length;
  if (len < 4 || binary.charCodeAt(0) !== 0xff || binary.charCodeAt(1) !== 0xd8) {
    return null;
  }
  let pos = 2;
  while (pos + 3 < len) {
    if (binary.charCodeAt(pos) !== 0xff) {
      pos++;
      continue;
    }
    while (pos < len && binary.charCodeAt(pos) === 0xff) pos++;
    if (pos >= len) break;
    const marker = binary.charCodeAt(pos++);
    if (marker === 0xd9 || marker === 0xda) break;
    if ((marker >= 0xd0 && marker <= 0xd7) || marker === 0x01) continue;
    if (pos + 1 >= len) break;
    const segLen = (binary.charCodeAt(pos) << 8) | binary.charCodeAt(pos + 1);
    if (segLen < 2 || pos + segLen > len) break;
    // SOF0..SOF3, SOF5..SOF7, SOF9..SOF11, SOF13..SOF15 carry image height and width.
    const isSof =
      (marker >= 0xc0 && marker <= 0xc3) ||
      (marker >= 0xc5 && marker <= 0xc7) ||
      (marker >= 0xc9 && marker <= 0xcb) ||
      (marker >= 0xcd && marker <= 0xcf);
    if (isSof && segLen >= 7) {
      const h = (binary.charCodeAt(pos + 3) << 8) | binary.charCodeAt(pos + 4);
      const w = (binary.charCodeAt(pos + 5) << 8) | binary.charCodeAt(pos + 6);
      if (w > 0 && h > 0) return { w, h };
      return null;
    }
    pos += segLen;
  }
  return null;
}

export function formatCompactBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes < 0) return "";
  if (bytes < 1024) return `${Math.round(bytes)} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}
