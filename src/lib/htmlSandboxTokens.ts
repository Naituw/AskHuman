/**
 * Theme tokens for the sandboxed HTML documents (inline previews, attachment panel).
 *
 * A page written for an agent host that publishes theme variables (`--background`, `--foreground`,
 * `--primary`, `--viz-series-1`, `--font-size-base`, ...) draws itself in the app's own colours and type
 * instead of browser defaults. The variable names follow that convention so one page looks right in
 * every host; the values are the app's, read from its stylesheet when the document is built.
 *
 * Only plain values travel: the host reads its own custom properties and writes them into the sandbox
 * document's `<style>`. Nothing inside the sandbox is ever read back, and the sandbox gains no capability.
 */

import type { HtmlTheme } from "./htmlSandbox";

export interface SandboxHostTokens {
  /** The window base colour; stands in for the surface when none can be measured. */
  bg: string;
  /**
   * The colour the surroundings really paint behind the block. A page that fills itself with `--background`
   * (the convention gives it the host surface) then blends into a card, a note or a quote around it, while
   * the frame itself stays transparent.
   */
  surface: string;
  /** Body text of a message. */
  text: string;
  textSecondary: string;
  /** Link colour of a message. */
  link: string;
  border: string;
  controlBorder: string;
  /** Low-alpha washes that sit on the surface (cards, soft fills). */
  cardBg: string;
  bgElevated: string;
  accent: string;
  /** Vivid fills (chart series). The same hue as text uses the deeper `greenInk` / SYSTEM_COLORS `orangeInk`. */
  orange: string;
  green: string;
  /** The app's own green for text: clear on the light surface, where its fill green is too pale to read. */
  greenInk: string;
  purple: string;
  teal: string;
  fontSans: string;
  fontMono: string;
  fontSize: string;
  radiusSm: string;
  radius: string;
  radiusLg: string;
}

const FONT_SANS =
  '-apple-system, "SF Pro Text", system-ui, "Segoe UI", "Helvetica Neue", Arial, "PingFang SC", "Microsoft YaHei", sans-serif';
const FONT_MONO = 'ui-monospace, "SF Mono", SFMono-Regular, Menlo, Consolas, "Liberation Mono", monospace';

// Mirrors styles/tokens.css; used where the host cannot be read (unit tests, a missing property).
const DEFAULT_TOKENS: Record<HtmlTheme, SandboxHostTokens> = {
  light: {
    bg: "#f0f0f2",
    surface: "#f0f0f2",
    text: "#303033",
    textSecondary: "rgba(0, 0, 0, 0.55)",
    link: "#1857c8",
    border: "rgba(0, 0, 0, 0.08)",
    controlBorder: "rgba(0, 0, 0, 0.16)",
    cardBg: "rgba(0, 0, 0, 0.05)",
    bgElevated: "rgba(0, 0, 0, 0.045)",
    accent: "#0a84ff",
    orange: "#ff9500",
    green: "#34c759",
    greenInk: "#1c9b41",
    purple: "#af52de",
    teal: "#2fa8bf",
    fontSans: FONT_SANS,
    fontMono: FONT_MONO,
    fontSize: "14px",
    radiusSm: "6px",
    radius: "8px",
    radiusLg: "10px",
  },
  dark: {
    bg: "#1e1e1e",
    surface: "#1e1e1e",
    text: "#dedee2",
    textSecondary: "rgba(255, 255, 255, 0.62)",
    link: "#75b2ff",
    border: "rgba(255, 255, 255, 0.09)",
    controlBorder: "rgba(255, 255, 255, 0.15)",
    cardBg: "rgba(255, 255, 255, 0.085)",
    bgElevated: "rgba(255, 255, 255, 0.08)",
    accent: "#0a84ff",
    orange: "#ff9f0a",
    green: "#30d158",
    greenInk: "#30d158",
    purple: "#bf5af2",
    teal: "#4cc3d9",
    fontSans: FONT_SANS,
    fontMono: FONT_MONO,
    fontSize: "14px",
    radiusSm: "6px",
    radius: "8px",
    radiusLg: "10px",
  },
};

// The app has no tokens for these; the system palette per theme. `redInk` and `orangeInk` are the steps for text
// and rules (the semantic `--red` / `--orange`): on the light surface the vivid system colours are too pale to
// read as small text, and a page tints washes and labels with them. Dark already reads well with the vivid ones.
const SYSTEM_COLORS: Record<HtmlTheme, { red: string; redInk: string; orangeInk: string; yellow: string; pink: string }> = {
  light: { red: "#ff3b30", redInk: "#e02e2a", orangeInk: "#e25507", yellow: "#ffcc00", pink: "#ff2d55" },
  dark: { red: "#ff453a", redInk: "#ff453a", orangeInk: "#ff9f0a", yellow: "#ffd60a", pink: "#ff375f" },
};

/** Which custom property of the host fills which token. */
const HOST_PROPERTIES: ReadonlyArray<readonly [Exclude<keyof SandboxHostTokens, "fontSize" | "surface">, string]> = [
  ["bg", "--bg"],
  ["text", "--md-body"],
  ["textSecondary", "--text-secondary"],
  ["link", "--md-link"],
  ["border", "--border"],
  ["controlBorder", "--control-border"],
  ["cardBg", "--card-bg"],
  ["bgElevated", "--bg-elevated"],
  ["accent", "--accent"],
  ["orange", "--accent-orange"],
  ["green", "--accent-green"],
  ["greenInk", "--rec-badge-fg"],
  ["purple", "--accent-annotation"],
  ["teal", "--note"],
  ["fontSans", "--font-sans"],
  ["fontMono", "--font-mono"],
  ["radiusSm", "--radius-sm"],
  ["radius", "--radius-md"],
  ["radiusLg", "--radius-lg"],
];

/**
 * A value goes into a `<style>` element of a document we hand to an Agent's page, so only a plain CSS value
 * is let through. Nothing a real token needs (colours, font lists, lengths) uses these characters.
 */
export function isSafeTokenValue(value: string): boolean {
  return value.trim().length > 0 && value.length <= 400 && !/[<>{};\\]|\/\*/.test(value);
}

export interface Rgba {
  /** 0-255 */
  r: number;
  g: number;
  b: number;
  /** 0-1 */
  a: number;
}

/**
 * Parses a colour in the forms engines serialise sRGB as for a computed `background-color` (`rgb()` / `rgba()`
 * with commas or spaces and the alpha after a comma or a slash, `color(srgb r g b / a)`) and in the hex form a
 * token is written in. Another colour space or a keyword other than `transparent` gives null.
 */
export function parseComputedColor(value: string): Rgba | null {
  const text = value.trim().toLowerCase();
  if (text === "transparent") return { r: 0, g: 0, b: 0, a: 0 };
  const hexDigits = /^#([0-9a-f]{3,4}|[0-9a-f]{6}|[0-9a-f]{8})$/.exec(text)?.[1];
  if (hexDigits) {
    const digits = hexDigits.length <= 4 ? [...hexDigits].map(c => c + c).join("") : hexDigits;
    const pair = (i: number): number => parseInt(digits.slice(i, i + 2), 16);
    return { r: pair(0), g: pair(2), b: pair(4), a: digits.length === 8 ? pair(6) / 255 : 1 };
  }
  const rgb = /^rgba?\(([^)]+)\)$/.exec(text);
  const srgb = rgb ? null : /^color\(\s*srgb\s+([^)]+)\)$/.exec(text);
  const body = rgb?.[1] ?? srgb?.[1];
  if (body === undefined) return null;
  const parts = body.split(/[\s,/]+/).filter(Boolean);
  if (parts.length < 3 || parts.length > 4) return null;
  // `rgb()` channels are 0-255 (or percent); `color(srgb)` channels are 0-1 (or percent).
  const scale = rgb ? 255 : 1;
  const channel = (part: string): number =>
    (part.endsWith("%") ? parseFloat(part) / 100 : parseFloat(part) / scale) * 255;
  const alpha = parts[3] === undefined ? 1 : parts[3].endsWith("%") ? parseFloat(parts[3]) / 100 : parseFloat(parts[3]);
  const color = { r: channel(parts[0]), g: channel(parts[1]), b: channel(parts[2]), a: alpha };
  if (![color.r, color.g, color.b, color.a].every(Number.isFinite)) return null;
  const clamp = (n: number, max: number): number => Math.min(max, Math.max(0, n));
  return { r: clamp(color.r, 255), g: clamp(color.g, 255), b: clamp(color.b, 255), a: clamp(color.a, 1) };
}

/** `top` painted over `below` (the standard source-over blend). */
function over(top: Rgba, below: Rgba): Rgba {
  const a = top.a + below.a * (1 - top.a);
  if (a <= 0) return { r: 0, g: 0, b: 0, a: 0 };
  const mix = (t: number, b: number): number => (t * top.a + b * below.a * (1 - top.a)) / a;
  return { r: mix(top.r, below.r), g: mix(top.g, below.g), b: mix(top.b, below.b), a };
}

function formatColor({ r, g, b, a }: Rgba): string {
  const rgb = `${Math.round(r)} ${Math.round(g)} ${Math.round(b)}`;
  return a >= 0.995 ? `rgb(${rgb})` : `rgb(${rgb} / ${Math.round(a * 1000) / 1000})`;
}

/**
 * The colour the surroundings paint behind `anchor`: the background layers of the element and its ancestors,
 * blended from the nearest opaque one outwards (a note card is a translucent wash on the page, a quote a tint
 * on the card). `fallback` stands in below the outermost layer when none of them is opaque, as it is for a
 * window that shows through. A layer in a colour space `parseComputedColor` does not read counts as transparent.
 * Null when nothing paints behind the anchor (the caller keeps its own window colour as it is) or when no layer
 * is opaque and `fallback` cannot be read.
 */
export function paintedSurface(anchor: Element, fallback: string): string | null {
  const layers: Rgba[] = [];
  let base: Rgba | null = null;
  for (let el: Element | null = anchor; el; el = el.parentElement) {
    const layer = parseComputedColor(getComputedStyle(el).backgroundColor);
    if (!layer || layer.a <= 0) continue;
    if (layer.a >= 0.995) {
      base = layer;
      break;
    }
    layers.push(layer);
  }
  if (!base && layers.length === 0) return null;
  if (!base) base = parseComputedColor(fallback);
  if (!base) return null;
  // `layers` runs from the nearest ancestor outwards: the outermost is painted first.
  for (const layer of layers.reverse()) base = over(layer, base);
  return formatColor(base);
}

/**
 * The host's tokens as they are in effect at `anchor` (a message body inherits the theme class of the
 * document). Whatever cannot be read keeps the static default of the theme.
 */
export function readHostSandboxTokens(anchor: Element | null | undefined, theme: HtmlTheme): SandboxHostTokens {
  const tokens: SandboxHostTokens = { ...DEFAULT_TOKENS[theme] };
  if (!anchor || typeof getComputedStyle !== "function") return tokens;
  const style = getComputedStyle(anchor);
  for (const [key, property] of HOST_PROPERTIES) {
    const value = style.getPropertyValue(property).trim();
    if (isSafeTokenValue(value)) tokens[key] = value;
  }
  // The surface behind the anchor is what its ancestors paint; the window colour when they paint nothing opaque.
  tokens.surface = tokens.bg;
  const surface = paintedSurface(anchor, tokens.bg);
  if (surface && isSafeTokenValue(surface)) tokens.surface = surface;
  // The type scale is the one of the message text the page sits in; elsewhere (the attachment panel) the default stays.
  const body = anchor.closest(".markdown-body");
  const size = body ? getComputedStyle(body).fontSize : "";
  if (/^\d+(\.\d+)?px$/.test(size)) tokens.fontSize = size;
  return tokens;
}

/** The custom properties (`--name: value;` declarations, no selector) a sandbox document gets on `:root`. */
export function sandboxTokenDeclarations(theme: HtmlTheme, host?: SandboxHostTokens): string {
  const t = host ?? DEFAULT_TOKENS[theme];
  const system = SYSTEM_COLORS[theme];
  return [
    `--background: ${t.surface}`,
    `--foreground: ${t.text}`,
    `--card: ${t.cardBg}`,
    `--card-foreground: ${t.text}`,
    `--popover: ${t.surface}`,
    `--popover-foreground: ${t.text}`,
    `--primary: ${t.accent}`,
    "--primary-foreground: #ffffff",
    `--secondary: ${t.bgElevated}`,
    `--secondary-foreground: ${t.text}`,
    `--muted: ${t.bgElevated}`,
    `--muted-foreground: ${t.textSecondary}`,
    `--accent: color-mix(in srgb, ${t.accent} 14%, transparent)`,
    `--accent-foreground: ${t.text}`,
    `--destructive: ${system.redInk}`,
    `--border: ${t.border}`,
    `--input: ${t.controlBorder}`,
    `--ring: color-mix(in srgb, ${t.accent} 45%, transparent)`,
    `--blue: ${t.accent}`,
    `--orange: ${system.orangeInk}`,
    `--green: ${t.greenInk}`,
    `--red: ${system.redInk}`,
    `--purple: ${t.purple}`,
    `--yellow: ${system.yellow}`,
    `--viz-series-1: ${t.accent}`,
    `--viz-series-2: ${t.orange}`,
    `--viz-series-3: ${t.green}`,
    `--viz-series-4: ${t.purple}`,
    `--viz-series-5: ${system.pink}`,
    `--viz-series-6: ${t.teal}`,
    `--link: ${t.link}`,
    `--font-sans: ${t.fontSans}`,
    `--font-mono: ${t.fontMono}`,
    `--font-size-base: ${t.fontSize}`,
    `--radius: ${t.radius}`,
    `--radius-sm: ${t.radiusSm}`,
    `--radius-lg: ${t.radiusLg}`,
  ].join("; ") + ";";
}
