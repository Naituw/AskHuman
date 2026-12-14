import { openPath } from "./ipc";

export type MarkdownLink =
  | { kind: "open"; target: string }
  | { kind: "fragment"; target: string };

/** Resolve the authored href, before the WebView turns file paths into app URLs. */
export function resolveMarkdownLink(href: string, baseDirectory = ""): MarkdownLink | null {
  const value = href.trim();
  if (!value) return null;
  if (/^(https?:|mailto:)/i.test(value) || value.startsWith("//")) {
    try {
      return { kind: "open", target: new URL(value.startsWith("//") ? `https:${value}` : value).href };
    } catch { return null; }
  }
  if (value.startsWith("#")) {
    try { return { kind: "fragment", target: decodeURIComponent(value.slice(1)) }; }
    catch { return null; }
  }

  let path = value.split(/[?#]/, 1)[0];
  if (/^file:/i.test(value)) {
    try {
      const url = new URL(value);
      // Reject remote-host file:// URLs (would map to UNC/SMB on Windows and leak Net-NTLMv2).
      if (url.host && url.host.toLowerCase() !== "localhost") return null;
      path = url.pathname;
      if (/^\/[a-z]:\//i.test(path)) path = path.slice(1);
    } catch { return null; }
  } else if (!/^[a-z]:(?:[\\/]|%5c|%2f)/i.test(path) && /^[a-z][a-z\d+.-]*:/i.test(path)) {
    return null;
  }
  // Agent file citations append a line and optional column; they are not part of the filename.
  path = path.replace(/:\d+(?::\d+)?$/, "");
  try { path = decodeURIComponent(path); } catch { return null; }
  if (!path || path.includes("\0")) return null;
  if (path.startsWith("\\\\") || path.startsWith("//")) return null;
  if (!path.startsWith("/") && !/^[a-z]:[\\/]/i.test(path)) {
    // A relative file belongs to its request's project, never to the app resource origin.
    if (!baseDirectory || baseDirectory.startsWith("\\\\") || baseDirectory.startsWith("//")) return null;
    const separator = /^[a-z]:[\\/]/i.test(baseDirectory) ? "\\" : "/";
    path = `${baseDirectory.replace(/[\\/]$/, "")}${separator}${path}`;
  }
  return { kind: "open", target: path };
}

/**
 * The folder a file path lives in, in either separator style. A Windows verbatim prefix (`\\?\`, what the
 * canonical path of a file carries) is dropped first: it does not accept `/`, which authored links use.
 */
export function directoryOf(path: string): string {
  const plain = path.startsWith("\\\\?\\UNC\\") ? `\\\\${path.slice(8)}`
    : path.startsWith("\\\\?\\") ? path.slice(4)
    : path;
  const cut = Math.max(plain.lastIndexOf("/"), plain.lastIndexOf("\\"));
  return cut > 0 ? plain.slice(0, cut) : cut === 0 ? plain.slice(0, 1) : "";
}

/** The local path a resolved link points at; null for web links, fragments and everything unresolved. */
export function localFileTarget(link: MarkdownLink | null): string | null {
  // Web destinations come back as normalized URLs, local ones as paths: a drive letter is one character.
  return link?.kind === "open" && !/^(?:https?|mailto):/i.test(link.target) ? link.target : null;
}

interface FilePosition {
  path: string;
  line?: number;
  column?: number;
  endLine?: number;
}

function normalizeFilePath(path: string): string {
  return path.replace(/\\/g, "/").replace(/^\.\//, "").replace(/\/+$/, "");
}

function parseHashPosition(hash: string): Omit<FilePosition, "path"> | null {
  const match = /^#l(\d+)(?:c(\d+)|-l?(\d+))?$/i.exec(hash);
  if (!match) return null;
  const line = Number(match[1]);
  const column = match[2] !== undefined ? Number(match[2]) : undefined;
  const endLine = match[3] !== undefined ? Number(match[3]) : undefined;
  return { line, column, endLine };
}

function splitColonPosition(raw: string): FilePosition {
  const match = /:(\d+)(?::(\d+)|-(\d+))?$/.exec(raw);
  if (!match) return { path: raw };
  return {
    path: raw.slice(0, match.index),
    line: Number(match[1]),
    column: match[2] !== undefined ? Number(match[2]) : undefined,
    endLine: match[3] !== undefined ? Number(match[3]) : undefined,
  };
}

function parseFileDestination(href: string, resolvedPath?: string): (FilePosition & { windows: boolean }) | null {
  const value = href.trim();
  if (!value) return null;
  const hashIndex = value.indexOf("#");
  const hash = hashIndex >= 0 ? value.slice(hashIndex) : "";
  const beforeHash = hashIndex >= 0 ? value.slice(0, hashIndex) : value;
  const queryIndex = beforeHash.indexOf("?");
  let rawPath = queryIndex >= 0 ? beforeHash.slice(0, queryIndex) : beforeHash;
  if (/^file:/i.test(rawPath)) {
    rawPath = rawPath.replace(/^file:\/\/(?:localhost)?/i, "");
    if (/^\/[a-z]:(?:[\\/]|%2f|%5c)/i.test(rawPath)) rawPath = rawPath.slice(1);
  }
  const colonPos = splitColonPosition(rawPath);
  const hashPos = colonPos.line === undefined ? parseHashPosition(hash) : null;
  let path = resolvedPath;
  if (!path) {
    try { path = decodeURIComponent(colonPos.path); } catch { path = colonPos.path; }
  }
  const normalized = normalizeFilePath(path);
  if (!normalized) return null;
  return {
    path: normalized,
    line: colonPos.line ?? hashPos?.line,
    column: colonPos.column ?? hashPos?.column,
    endLine: colonPos.endLine ?? hashPos?.endLine,
    windows: /^[a-z]:\//i.test(normalized),
  };
}

/**
 * Whether an inline-code link label names the file (or path + line) that `href` points to.
 * Follows T3 Code's `isMarkdownFileLinkLabel` contract so `[`plan.md`](...)` renders like
 * `[plan.md](...)` while symbol links such as `[`foo()`](./a.ts)` keep their code styling.
 */
export function isFileLinkLabel(label: string, href: string, resolvedPath?: string): boolean {
  const destination = parseFileDestination(href, resolvedPath);
  if (!destination) return false;
  const trimmed = label.trim();
  if (!trimmed) return false;

  const destinationPath = destination.windows ? destination.path.toLowerCase() : destination.path;
  const matches = (candidate: FilePosition): boolean => {
    if (
      (candidate.line !== undefined && destination.line !== undefined && candidate.line !== destination.line) ||
      (candidate.column !== undefined && destination.column !== undefined && candidate.column !== destination.column) ||
      (candidate.endLine !== undefined && destination.endLine !== undefined && candidate.endLine !== destination.endLine)
    ) {
      return false;
    }
    let labelPath = normalizeFilePath(candidate.path);
    if (!labelPath) return candidate.line !== undefined && candidate.line === destination.line;
    if (destination.windows) labelPath = labelPath.toLowerCase();
    return destinationPath === labelPath || destinationPath.endsWith(`/${labelPath}`);
  };

  const hashIndex = trimmed.lastIndexOf("#");
  if (hashIndex >= 0) {
    const hashPos = parseHashPosition(trimmed.slice(hashIndex));
    if (hashPos && matches({ path: trimmed.slice(0, hashIndex), ...hashPos })) {
      return true;
    }
  }
  return matches(splitColonPosition(trimmed));
}

/** Always cancel link navigation, including unsupported or malformed destinations. */
export function handleMarkdownLinkClick(
  event: MouseEvent,
  baseDirectory = "",
  allowLocalFiles = true,
): boolean {
  const element = event.target instanceof Element ? event.target : (event.target as Node | null)?.parentElement;
  const anchor = element?.closest("a[href]");
  if (!anchor) return false;
  event.preventDefault();
  event.stopPropagation();
  const link = resolveMarkdownLink(anchor.getAttribute("href") ?? "", baseDirectory);
  if (link?.kind === "open") {
    if (!allowLocalFiles && localFileTarget(link)) return true;
    void openPath(link.target).catch(() => {});
  } else if (link?.kind === "fragment") {
    const root = event.currentTarget;
    if (root instanceof Element) {
      Array.from(root.querySelectorAll<HTMLElement>("[id]")).find(node => node.id === link.target)?.scrollIntoView();
    }
  }
  return true;
}
