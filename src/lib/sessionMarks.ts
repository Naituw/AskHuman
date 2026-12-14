// Session marks: what a person puts on a session to tell it apart (docs/specs/session-marks.md).
// A mark is a one-character glyph (or a built-in icon), a colour and an optional short label. The daemon owns the
// store; this file holds what both sides must agree on. The vocabulary is `sessionMarkVocab.json`, which the daemon
// reads too, and `sessionMarkCases.json` holds both implementations to the same answers.
import vocab from "./sessionMarkVocab.json";

export type MarkColor = "red" | "orange" | "gold" | "green" | "teal" | "blue" | "indigo" | "violet" | "pink" | "slate";

export interface SessionMark {
  /** One text character, or `i:<name>` for a built-in icon. */
  glyph: string;
  color: MarkColor;
  /** Short text next to the title; empty for none. */
  label: string;
}

/** A mark as the store lists it: the time it was written orders the common marks. */
export interface StoredSessionMark extends SessionMark {
  updatedAtMs: number;
}

export const MARK_COLORS = vocab.colors as MarkColor[];
export const MARK_ICON_NAMES: readonly string[] = vocab.icons;
export const MAX_LABEL_CHARS: number = vocab.maxLabelChars;
export const ICON_PREFIX = "i:";
/** The glyph of a mark that only has a colour. */
export const DEFAULT_GLYPH = `${ICON_PREFIX}circle`;

/**
 * The fills of the colour ids. They share one luminance, so white on any of them reads alike and no colour shouts
 * over the others.
 */
export const MARK_COLOR_HEX: Record<MarkColor, string> = {
  red: "#DD313D",
  orange: "#C45413",
  gold: "#9E6C08",
  green: "#2A8549",
  teal: "#178479",
  blue: "#1E75D8",
  indigo: "#646ADB",
  violet: "#965ACB",
  pink: "#D03984",
  slate: "#6A7787",
};

type Range = [number, number];
const EMOJI = vocab.emojiRanges as Range[];
const BLOCKED = vocab.blockedRanges as Range[];
const SEPARATORS = vocab.separatorRanges as Range[];

function inRanges(ranges: Range[], codePoint: number): boolean {
  return ranges.some(([low, high]) => codePoint >= low && codePoint <= high);
}

export function isIconGlyph(glyph: string): boolean {
  return glyph.startsWith(ICON_PREFIX);
}

export function iconNameOf(glyph: string): string {
  return glyph.slice(ICON_PREFIX.length);
}

export function isMarkColor(value: unknown): value is MarkColor {
  return typeof value === "string" && (MARK_COLORS as string[]).includes(value);
}

/**
 * The glyph as it is stored, or null when it is not one: exactly one text character (letters in upper case) that is
 * not an invisible mark, a lone combining mark or a colour emoji, or the name of a built-in icon.
 */
export function normalizeGlyph(raw: string): string | null {
  if (raw.startsWith(ICON_PREFIX)) return MARK_ICON_NAMES.includes(iconNameOf(raw)) ? raw : null;
  const chars = Array.from(raw);
  if (chars.length !== 1) return null;
  const only = chars[0];
  const codePoint = only.codePointAt(0)!;
  if (inRanges(BLOCKED, codePoint) || inRanges(EMOJI, codePoint)) return null;
  const upper = only.toUpperCase();
  // `ß` becomes two letters: keep the character as it was typed.
  return Array.from(upper).length === 1 ? upper : only;
}

/**
 * The label as it is stored (white space collapsed, may be empty), or null when it is too long or holds an invisible
 * mark or a colour emoji.
 */
export function normalizeLabel(raw: string): string | null {
  const words: string[] = [];
  let word = "";
  for (const c of raw) {
    const codePoint = c.codePointAt(0)!;
    if (inRanges(SEPARATORS, codePoint)) {
      if (word) words.push(word);
      word = "";
    } else if (inRanges(BLOCKED, codePoint) || inRanges(EMOJI, codePoint)) {
      return null;
    } else {
      word += c;
    }
  }
  if (word) words.push(word);
  const label = words.join(" ");
  return Array.from(label).length <= MAX_LABEL_CHARS ? label : null;
}

/** The key of a session in the store and in every lookup: `{agent}:{session id}`. */
export function markKey(agentKind: string, sessionId: string): string {
  return `${agentKind}:${sessionId.trim()}`;
}

/**
 * What a draft shows and saves as its glyph: the one typed, else the label's first character, else the plain dot, so
 * a mark that only has a colour still has a face.
 */
export function draftGlyph(glyphInput: string, labelInput: string): string {
  const typed = normalizeGlyph(glyphInput.trim());
  if (typed) return typed;
  const first = Array.from(labelInput.trim())[0];
  return (first && normalizeGlyph(first)) || DEFAULT_GLYPH;
}

/** A mark as the fields of its editor hold it, before it is a mark. */
export interface MarkDraft {
  glyph: string;
  color: MarkColor;
  /** A colour nobody picked is only a suggestion: with nothing else typed there is no mark. */
  colorTouched: boolean;
  label: string;
}

/** The draft of a session's mark, or of no mark yet: `suggested` is the colour offered then. */
export function draftOf(mark: SessionMark | null, suggested: MarkColor): MarkDraft {
  return mark
    ? { glyph: mark.glyph, color: mark.color, colorTouched: true, label: mark.label }
    : { glyph: "", color: suggested, colorTouched: false, label: "" };
}

/** The mark a draft comes to, `null` when nothing was typed or picked. */
export function markOfDraft(draft: MarkDraft): SessionMark | null {
  if (draft.glyph === "" && draft.label.trim() === "" && !draft.colorTouched) return null;
  return { glyph: draftGlyph(draft.glyph, draft.label), color: draft.color, label: normalizeLabel(draft.label) ?? draft.label.trim() };
}

/** The marks in use, most used first (the most recently written first among equals), without `skip`. */
export function commonMarks(marks: Readonly<Record<string, StoredSessionMark>>, skip?: SessionMark | null, limit = 6): SessionMark[] {
  const sameMark = (a: SessionMark, b: SessionMark) => a.glyph === b.glyph && a.color === b.color && a.label === b.label;
  const groups: { mark: SessionMark; uses: number; latest: number }[] = [];
  for (const stored of Object.values(marks)) {
    const mark: SessionMark = { glyph: stored.glyph, color: stored.color, label: stored.label };
    if (skip && sameMark(mark, skip)) continue;
    const group = groups.find((entry) => sameMark(entry.mark, mark));
    if (group) {
      group.uses += 1;
      group.latest = Math.max(group.latest, stored.updatedAtMs);
    } else {
      groups.push({ mark, uses: 1, latest: stored.updatedAtMs });
    }
  }
  groups.sort((a, b) => b.uses - a.uses || b.latest - a.latest);
  return groups.slice(0, limit).map((group) => group.mark);
}

/** A colour no session uses yet; the least used one when every colour is taken. */
export function nextFreeColor(marks: Readonly<Record<string, StoredSessionMark>>): MarkColor {
  const uses = new Map<MarkColor, number>(MARK_COLORS.map((color) => [color, 0]));
  for (const mark of Object.values(marks)) uses.set(mark.color, (uses.get(mark.color) ?? 0) + 1);
  let best = MARK_COLORS[0];
  for (const color of MARK_COLORS) if ((uses.get(color) ?? 0) < (uses.get(best) ?? 0)) best = color;
  return best;
}
