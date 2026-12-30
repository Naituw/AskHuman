// Inline references to an Agent session inside message text: `[label](askhuman://agent/<kind>:<id_or_prefix>)`
// (element `agent-ref` of docs/message-elements.json, spec docs/specs/agent-refs.md).
// The Rust twin is src-tauri/src/agent_refs.rs; both pass 100% of ios/Fixtures/wire-v1/agent_refs.json.
import type { AgentKind } from "./types";

export const AGENT_REF_PREFIX = "askhuman://agent/";
export const AGENT_REF_MIN_ID_CHARS = 4;
export const AGENT_REF_MAX_ID_CHARS = 128;
const AGENT_REF_MAX_KIND_CHARS = 16;
export const AGENT_REF_LABEL_CHARS = 30;
export const AGENT_SHORT_ID_DEFAULT_CHARS = 8;
export const AGENT_SHORT_ID_UUIDV7_CHARS = 18;
const MAX_LABEL_BYTES = 500;
const MAX_TARGET_BYTES = AGENT_REF_PREFIX.length + AGENT_REF_MAX_KIND_CHARS + 1 + AGENT_REF_MAX_ID_CHARS + 16;

export const AGENT_KINDS: readonly AgentKind[] = [
  "claude",
  "codex",
  "cursor",
  "grok",
  "pi",
  "antigravity",
  "dsh",
];

export const AGENT_KIND_LABELS: Readonly<Record<AgentKind, string>> = {
  claude: "Claude Code",
  codex: "Codex",
  cursor: "Cursor",
  grok: "Grok",
  pi: "Pi",
  antigravity: "Antigravity",
  dsh: "DeepSeek Harness",
};

const AGENT_KIND_SET: ReadonlySet<string> = new Set(AGENT_KINDS);

export interface AgentRefTarget {
  kind: AgentKind;
  /** Full session ID or unique prefix, preserving its written case. */
  id: string;
  /** Canonical normalized key `"<kind>:<id>"` with lowercase `<kind>`. */
  key: string;
}

export interface FoundAgentRef {
  /** Author label between `[` and `]` with ASCII punctuation escapes removed. */
  label: string;
  target: AgentRefTarget;
  /** UTF-16 start index of `[` in the source text. */
  start: number;
  /** UTF-16 end index (exclusive, right after `)`) in the source text. */
  end: number;
}

/** Lowercase ASCII letters only; rejects Unicode case folding such as Kelvin sign (U+212A). */
function asciiLower(text: string): string {
  return text.replace(/[A-Z]/g, (c) => String.fromCharCode(c.charCodeAt(0) + 32));
}

function isAsciiPunctuationCode(code: number): boolean {
  return (
    (code >= 0x21 && code <= 0x2f) ||
    (code >= 0x3a && code <= 0x40) ||
    (code >= 0x5b && code <= 0x60) ||
    (code >= 0x7b && code <= 0x7e)
  );
}

function isAsciiHexCode(code: number): boolean {
  return (
    (code >= 0x30 && code <= 0x39) ||
    (code >= 0x41 && code <= 0x46) ||
    (code >= 0x61 && code <= 0x66)
  );
}

function isControlCode(point: number): boolean {
  return (point >= 0x00 && point <= 0x1f) || (point >= 0x7f && point <= 0x9f);
}

/** What Rust's `char::is_whitespace` calls white space (Unicode White_Space). */
function isWhitespace(point: number): boolean {
  return (
    (point >= 0x09 && point <= 0x0d) ||
    point === 0x20 ||
    point === 0x85 ||
    point === 0xa0 ||
    point === 0x1680 ||
    (point >= 0x2000 && point <= 0x200a) ||
    point === 0x2028 ||
    point === 0x2029 ||
    point === 0x202f ||
    point === 0x205f ||
    point === 0x3000
  );
}

function utf8ByteLengthOfCodePoint(point: number): number {
  if (point <= 0x7f) return 1;
  if (point <= 0x7ff) return 2;
  if (point <= 0xffff) return 3;
  return 4;
}

function utf8ByteLength(text: string): number {
  let bytes = 0;
  for (const ch of text) bytes += utf8ByteLengthOfCodePoint(ch.codePointAt(0)!);
  return bytes;
}

/** Strict ASCII case-insensitive match for the 7 supported agent kinds without trimming whitespace. */
export function parseAgentKind(raw: string): AgentKind | null {
  const lowered = asciiLower(raw);
  return AGENT_KIND_SET.has(lowered) ? (lowered as AgentKind) : null;
}

/** Canonical human-readable label for a supported AgentKind. */
export function agentKindLabel(kind: AgentKind): string {
  return AGENT_KIND_LABELS[kind];
}

/**
 * Whether `id` is a valid session ID or prefix for an inline agent reference:
 * 4..=128 ASCII chars in `[A-Za-z0-9_.-]`, rejecting `..` anywhere in the string.
 */
export function isAgentRefId(id: string): boolean {
  return (
    id.length >= AGENT_REF_MIN_ID_CHARS &&
    id.length <= AGENT_REF_MAX_ID_CHARS &&
    !id.includes("..") &&
    /^[A-Za-z0-9_.-]+$/.test(id)
  );
}

/** Parse a bare `"<kind>:<id_or_prefix>"` key with strict validation. */
export function parseAgentRefKey(raw: string): AgentRefTarget | null {
  const value = raw.trim();
  const sep = value.indexOf(":");
  if (sep < 0) return null;
  const kind = parseAgentKind(value.slice(0, sep));
  if (!kind) return null;
  const id = value.slice(sep + 1);
  if (!isAgentRefId(id)) return null;
  return { kind, id, key: `${kind}:${id}` };
}

/** Build the link target `askhuman://agent/<kind>:<id>`. */
export function agentHref(kind: AgentKind, id: string): string {
  return `${AGENT_REF_PREFIX}${kind}:${id}`;
}

/**
 * Parse an `askhuman://agent/<kind>:<id_or_prefix>` href target.
 * Scheme, host, and `<kind>` match ASCII case-insensitively and `<kind>` is normalized to lowercase;
 * `<id_or_prefix>` preserves its written case.
 */
export function parseAgentHref(target: string): AgentRefTarget | null {
  const value = target.trim();
  if (value.length < AGENT_REF_PREFIX.length) return null;
  if (asciiLower(value.slice(0, AGENT_REF_PREFIX.length)) !== AGENT_REF_PREFIX) return null;
  const rest = value.slice(AGENT_REF_PREFIX.length);
  const sep = rest.indexOf(":");
  if (sep < 0) return null;
  const kind = parseAgentKind(rest.slice(0, sep));
  if (!kind) return null;
  const id = rest.slice(sep + 1);
  if (!isAgentRefId(id)) return null;
  return { kind, id, key: `${kind}:${id}` };
}

/**
 * Extract the bare `sessionId` from a canonical `"<kind>:<full_session_id>"` string for
 * `openConsoleTarget(hostId, bareSessionId)` (matching `sessionSelectionKey(hostId, sessionId)`).
 * Preserves any colons that appear inside the session ID itself.
 */
export function bareSessionIdOf(resolvedId: string | null | undefined): string | null {
  if (!resolvedId) return null;
  const value = resolvedId.trim();
  const sep = value.indexOf(":");
  if (sep < 0) return null;
  if (!parseAgentKind(value.slice(0, sep))) return null;
  const bare = value.slice(sep + 1);
  return bare.length > 0 ? bare : null;
}

/** Whether `id` is a hyphenated RFC 9562 UUIDv7 (`xxxxxxxx-xxxx-7xxx-yxxx-xxxxxxxxxxxx`). */
export function isUuidV7(id: string): boolean {
  if (id.length !== 36) return false;
  if (id[8] !== "-" || id[13] !== "-" || id[18] !== "-" || id[23] !== "-") return false;
  if (id[14] !== "7") return false;
  const variant = id[19];
  if (variant !== "8" && variant !== "9" && variant !== "a" && variant !== "b" && variant !== "A" && variant !== "B") {
    return false;
  }
  for (let i = 0; i < 36; i++) {
    if (i === 8 || i === 13 || i === 18 || i === 23) continue;
    if (!isAsciiHexCode(id.charCodeAt(i))) return false;
  }
  return true;
}

/**
 * Compute a UUIDv7-aware shortest unique prefix for `sessionId` among `peersOfSameKind`.
 * - Standard / UUIDv4 IDs start at 8 chars.
 * - UUIDv7 IDs start at 18 chars (`xxxxxxxx-xxxx-7xxx`).
 * - Extends 1 Unicode scalar at a time while colliding with any distinct non-empty peer ID.
 */
export function shortAgentId(sessionId: string, peersOfSameKind: Iterable<string> = []): string {
  const minLen = isUuidV7(sessionId) ? AGENT_SHORT_ID_UUIDV7_CHARS : AGENT_SHORT_ID_DEFAULT_CHARS;
  const scalars = [...sessionId];
  if (scalars.length <= minLen) return sessionId;
  const others: string[] = [];
  for (const peer of peersOfSameKind) {
    if (peer && peer !== sessionId) others.push(peer);
  }
  let len = minLen;
  while (len < scalars.length) {
    const candidate = scalars.slice(0, len).join("");
    if (others.some((other) => other.startsWith(candidate))) len += 1;
    else break;
  }
  return scalars.slice(0, len).join("");
}

const LABEL_SUBSTITUTES: ReadonlyMap<string, string> = new Map([
  ["[", "("],
  ["]", ")"],
  ["\\", "/"],
  ["`", "'"],
]);

/**
 * Sanitize a session's title as a Markdown link label: single line, syntax-breaking characters
 * neutralized, capped at {@link AGENT_REF_LABEL_CHARS} (30) Unicode scalar values, defaulting to `"session"`.
 */
export function agentLabelFor(text: string): string {
  let label = "";
  let chars = 0;
  let pendingSpace = false;
  for (const c of text) {
    if (isWhitespace(c.codePointAt(0)!)) {
      pendingSpace = label.length > 0;
      continue;
    }
    if (chars + (pendingSpace ? 1 : 0) + 1 > AGENT_REF_LABEL_CHARS) return `${label}…`;
    if (pendingSpace) {
      label += " ";
      chars += 1;
      pendingSpace = false;
    }
    label += LABEL_SUBSTITUTES.get(c) ?? c;
    chars += 1;
  }
  return label === "" ? "session" : label;
}

/** Build `[label](askhuman://agent/<kind>:<idOrShort>)` only when `idOrShort` satisfies {@link isAgentRefId}. */
export function tryAgentLink(kind: AgentKind, idOrShort: string, title?: string | null): string | null {
  if (!isAgentRefId(idOrShort)) return null;
  return `[${agentLabelFor(title ?? "")}](${agentHref(kind, idOrShort)})`;
}

/** Build `[label](askhuman://agent/<kind>:<idOrShort>)`. Prefer {@link tryAgentLink} for untrusted IDs. */
export function agentLink(kind: AgentKind, idOrShort: string, title?: string | null): string {
  return `[${agentLabelFor(title ?? "")}](${agentHref(kind, idOrShort)})`;
}

/** Remove CommonMark ASCII-punctuation backslash escapes inside `[label]`. */
function unescapeLabel(label: string): string {
  let out = "";
  for (let i = 0; i < label.length; i++) {
    if (label[i] === "\\" && i + 1 < label.length && isAsciiPunctuationCode(label.charCodeAt(i + 1))) {
      out += label[i + 1];
      i += 1;
    } else {
      out += label[i];
    }
  }
  return out;
}

function isOnlyWhitespace(text: string): boolean {
  for (const ch of text) {
    if (!isWhitespace(ch.codePointAt(0)!)) return false;
  }
  return true;
}

function fencedBlockEnd(text: string, start: number): number | null {
  let indent = 0;
  while (start + indent < text.length && text[start + indent] === " ") indent += 1;
  if (indent > 3) return null;
  const markerPos = start + indent;
  const marker = text[markerPos];
  if (marker !== "`" && marker !== "~") return null;
  let length = 0;
  while (markerPos + length < text.length && text[markerPos + length] === marker) length += 1;
  if (length < 3) return null;
  const firstNl = text.indexOf("\n", start);
  let position = firstNl === -1 ? text.length : firstNl + 1;
  while (position < text.length) {
    const nl = text.indexOf("\n", position);
    const next = nl === -1 ? text.length : nl + 1;
    let at = position;
    while (at < next && text[at] === " ") at += 1;
    let run = 0;
    while (at + run < next && text[at + run] === marker) run += 1;
    if (run >= length && isOnlyWhitespace(text.slice(at + run, next))) {
      return next;
    }
    position = next;
  }
  return text.length;
}

function codeSpanEnd(text: string, start: number): number {
  let length = 0;
  while (start + length < text.length && text[start + length] === "`") length += 1;
  let i = start + length;
  while (i < text.length) {
    if (text[i] !== "`") {
      i += 1;
      continue;
    }
    let run = 0;
    while (i + run < text.length && text[i + run] === "`") run += 1;
    if (run === length) return i + run;
    i += run;
  }
  return start + length;
}

function referenceAt(text: string, open: number): FoundAgentRef | null {
  let i = open + 1;
  const labelStart = i;
  let labelBytes = 0;
  let closed = false;
  while (i < text.length) {
    if (labelBytes > MAX_LABEL_BYTES) return null;
    const ch = text[i];
    if (ch === "\\") {
      if (i + 1 < text.length && isAsciiPunctuationCode(text.charCodeAt(i + 1))) {
        labelBytes += 2;
        i += 2;
      } else {
        labelBytes += 1;
        i += 1;
      }
      continue;
    }
    if (ch === "]") {
      closed = true;
      break;
    }
    if (ch === "[" || ch === "\n") return null;
    const point = text.codePointAt(i)!;
    labelBytes += utf8ByteLengthOfCodePoint(point);
    i += point > 0xffff ? 2 : 1;
  }
  if (!closed) return null;
  const labelEnd = i;
  i += 1;
  if (i >= text.length || text[i] !== "(") return null;
  i += 1;
  const targetStart = i;
  let close = -1;
  let targetBytes = 0;
  while (i < text.length) {
    if (text[i] === ")") {
      close = i;
      break;
    }
    const point = text.codePointAt(i)!;
    targetBytes += utf8ByteLengthOfCodePoint(point);
    if (targetBytes > MAX_TARGET_BYTES) return null;
    i += point > 0xffff ? 2 : 1;
  }
  if (close === -1) return null;
  const rawTarget = text.slice(targetStart, close);
  if (utf8ByteLength(rawTarget) > MAX_TARGET_BYTES) return null;
  const target = parseAgentHref(rawTarget);
  if (!target) return null;
  return {
    label: unescapeLabel(text.slice(labelStart, labelEnd)),
    target,
    start: open,
    end: close + 1,
  };
}

/** Cheap ASCII case-insensitive pre-check before scanning Markdown. */
export function mayContainAgentRef(text: string): boolean {
  return asciiLower(text).includes(AGENT_REF_PREFIX);
}

/** Find every inline agent session reference in `text`, skipping fenced code blocks, inline code spans, and images. */
export function findAgentRefs(text: string): FoundAgentRef[] {
  const found: FoundAgentRef[] = [];
  let i = 0;
  while (i < text.length) {
    const atLineStart = i === 0 || text[i - 1] === "\n";
    if (atLineStart) {
      const end = fencedBlockEnd(text, i);
      if (end !== null) {
        i = end;
        continue;
      }
    }
    const ch = text[i];
    if (ch === "\\") {
      i += i + 1 < text.length && isAsciiPunctuationCode(text.charCodeAt(i + 1)) ? 2 : 1;
    } else if (ch === "`") {
      i = codeSpanEnd(text, i);
    } else if (ch === "[" && i > 0 && text[i - 1] === "!") {
      i += 1;
    } else if (ch === "[") {
      const ref = referenceAt(text, i);
      if (ref) {
        found.push(ref);
        i = ref.end;
      } else {
        i += 1;
      }
    } else {
      i += 1;
    }
  }
  return found;
}

function cleanTitleSingleLine(raw: string): string | null {
  let out = "";
  let pendingSpace = false;
  for (const ch of raw) {
    const point = ch.codePointAt(0)!;
    if (isControlCode(point) || isWhitespace(point)) {
      pendingSpace = out.length > 0;
      continue;
    }
    if (pendingSpace) {
      out += " ";
      pendingSpace = false;
    }
    out += ch;
  }
  return out === "" ? null : out;
}

/** Plain-text flattened representation: `[<AgentLabel>] <liveTitle>`, `[<AgentLabel>] <authorLabel>`, or `[<AgentLabel>]`. */
export function plainAgentRef(kind: AgentKind, authorLabel: string, liveTitle?: string | null): string {
  const agentLabel = AGENT_KIND_LABELS[kind];
  const live = liveTitle ? cleanTitleSingleLine(liveTitle) : null;
  const trimmedAuthor = authorLabel.trim();
  const title = live ?? (trimmedAuthor !== "" ? trimmedAuthor : null);
  return title ? `[${agentLabel}] ${title}` : `[${agentLabel}]`;
}

/** Flatten all inline agent session references using optional live title map or resolver callback. */
export function flattenAgentRefs(
  text: string,
  titles?: Readonly<Record<string, string>> | ((target: AgentRefTarget) => string | null | undefined),
): string {
  if (!mayContainAgentRef(text)) return text;
  const refs = findAgentRefs(text);
  if (!refs.length) return text;
  const lookup = typeof titles === "function" ? titles : (target: AgentRefTarget) => titles?.[target.key];
  let out = "";
  let at = 0;
  for (const ref of refs) {
    out += text.slice(at, ref.start);
    out += plainAgentRef(ref.target.kind, ref.label, lookup(ref.target) ?? null);
    at = ref.end;
  }
  out += text.slice(at);
  return out;
}

/**
 * Extract normalized `"<kind>:<id>"` from a bare typed target (`kind:id`), a bare
 * `askhuman://agent/<kind>:<id>` URL, or a whole Markdown link `[label](askhuman://agent/<kind>:<id>)`.
 */
export function targetOfAgentReference(raw: string): string | null {
  const trimmed = raw.trim();
  const fromHref = parseAgentHref(trimmed);
  if (fromHref) return fromHref.key;
  const fromKey = parseAgentRefKey(trimmed);
  if (fromKey) return fromKey.key;
  const refs = findAgentRefs(trimmed);
  if (refs.length === 1 && refs[0].start === 0 && refs[0].end === trimmed.length) {
    return refs[0].target.key;
  }
  return null;
}
