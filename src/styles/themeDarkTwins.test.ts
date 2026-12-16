import { describe, expect, it, vi } from "vitest";

// Vitest hands CSS imports an empty string, so the stylesheets are read from disk.
type Fs = {
  readFileSync(path: string, encoding: "utf8"): string;
  readdirSync(path: string, options: { recursive: true }): string[];
};

/**
 * The dark theme reaches a window in two ways. `applyTheme` puts `theme-dark` on the page root only when dark was chosen; a window
 * that follows the system gets no class and is left to `prefers-color-scheme`. A rule written for `.theme-dark` alone therefore
 * misses every window that follows a dark system, which is the default setting. Every such rule needs a twin that says the same
 * under `@media (prefers-color-scheme: dark)` for `:root:not(.theme-light)`, and the other way round.
 */

interface Rule {
  selector: string;
  /** The declarations, one `property:value` each, sorted, so that spacing and order do not tell twins apart. */
  declarations: string;
  /** Whether the rule sits inside `@media (prefers-color-scheme: dark)`. */
  systemDark: boolean;
}

const SYSTEM_DARK = /\(\s*prefers-color-scheme\s*:\s*dark\s*\)/;
const CHOSEN_DARK = /\.theme-dark(?![\w-])/;
const FROM_SYSTEM = ":root:not(.theme-light)";
/** At-rules whose block holds rules of the same page, as opposed to `@keyframes` or `@font-face`. */
const CONTAINERS = /^@(media|supports|layer|container|scope)\b/;

/** The text up to the first `stop` character that is outside quotes and parentheses, or the whole of it. */
function scanTo(text: string, from: number, stop: string): number {
  let quote = "";
  let paren = 0;
  for (let i = from; i < text.length; i++) {
    const ch = text[i];
    if (quote) {
      if (ch === "\\") i++;
      else if (ch === quote) quote = "";
    } else if (ch === '"' || ch === "'") quote = ch;
    else if (ch === "(") paren++;
    else if (ch === ")") paren = Math.max(0, paren - 1);
    else if (paren === 0 && stop.includes(ch)) return i;
  }
  return text.length;
}

/** The index of the `}` that closes the block opened just before `from`. */
function blockEnd(text: string, from: number): number {
  let depth = 1;
  let quote = "";
  for (let i = from; i < text.length; i++) {
    const ch = text[i];
    if (quote) {
      if (ch === "\\") i++;
      else if (ch === quote) quote = "";
    } else if (ch === '"' || ch === "'") quote = ch;
    else if (ch === "{") depth++;
    else if (ch === "}" && --depth === 0) return i;
  }
  return text.length;
}

/** A selector with its runs of white space made one space, which is all that two spellings of it can differ by here. */
function spaced(text: string): string {
  return text.replace(/\s+/g, " ").trim();
}

/** A declaration without the spacing around its punctuation. */
function squash(text: string): string {
  return spaced(text).replace(/\s*([,:;()])\s*/g, "$1");
}

function declarationsOf(body: string): string {
  const parts: string[] = [];
  for (let i = 0; i < body.length; ) {
    const end = scanTo(body, i, ";");
    const part = squash(body.slice(i, end));
    if (part) parts.push(part.toLowerCase());
    i = end + 1;
  }
  return parts.sort().join(";");
}

function collect(css: string, systemDark: boolean, out: Rule[]): void {
  for (let i = 0; i < css.length; ) {
    const end = scanTo(css, i, "{;");
    if (end >= css.length) break;
    const prelude = css.slice(i, end).trim();
    if (css[end] === ";") {
      i = end + 1;
      continue;
    }
    const close = blockEnd(css, end + 1);
    const body = css.slice(end + 1, close);
    i = close + 1;
    if (prelude.startsWith("@")) {
      if (CONTAINERS.test(prelude)) collect(body, systemDark || SYSTEM_DARK.test(prelude), out);
      continue;
    }
    for (let from = 0; from < prelude.length; ) {
      const comma = scanTo(prelude, from, ",");
      const selector = spaced(prelude.slice(from, comma));
      if (selector) out.push({ selector, declarations: declarationsOf(body), systemDark });
      from = comma + 1;
    }
  }
}

/** The rules of a stylesheet; for a component, of the style blocks it holds. */
function rulesOf(source: string, isComponent: boolean): Rule[] {
  const css = isComponent
    ? [...source.matchAll(/<style\b[^>]*>([\s\S]*?)<\/style>/g)].map((block) => block[1]).join("\n")
    : source;
  const rules: Rule[] = [];
  collect(css.replace(/\/\*[\s\S]*?\*\//g, ""), false, rules);
  return rules;
}

/** What is missing, one line each: a rule for dark that was chosen with no twin for dark that the system brings, or the reverse. */
function missingTwins(rules: Rule[]): string[] {
  const missing: string[] = [];
  const has = (selector: string, systemDark: boolean, declarations: string) =>
    rules.some((r) => r.systemDark === systemDark && r.selector === selector && r.declarations === declarations);
  for (const rule of rules) {
    if (!rule.systemDark && CHOSEN_DARK.test(rule.selector)) {
      const twin = rule.selector.replace(CHOSEN_DARK, FROM_SYSTEM);
      if (!has(twin, true, rule.declarations)) missing.push(`${rule.selector} has no twin \`${twin}\` under prefers-color-scheme: dark`);
    }
    if (rule.systemDark && rule.selector.startsWith(FROM_SYSTEM)) {
      const twin = rule.selector.replace(FROM_SYSTEM, ".theme-dark");
      if (!has(twin, false, rule.declarations)) missing.push(`${rule.selector} (under prefers-color-scheme: dark) has no twin \`${twin}\``);
    }
  }
  return missing;
}

describe("the dark theme that is chosen and the dark theme that the system brings", () => {
  it("is told apart by the check: a rule for one with no twin for the other is reported", () => {
    const lone = rulesOf(".theme-dark .find { color: #ff7b72; }", false);
    expect(missingTwins(lone)).toHaveLength(1);

    const paired = rulesOf(
      `.theme-dark .find, .theme-dark mark.hit { color: #ff7b72; outline-color: red }
       @media (prefers-color-scheme: dark) {
         :root:not(.theme-light) mark.hit { outline-color: red; color: #ff7b72 }
         :root:not(.theme-light) .find { color:#ff7b72; outline-color:red; }
       }`,
      false,
    );
    expect(missingTwins(paired)).toEqual([]);

    const drifted = rulesOf(
      `.theme-dark .find { color: #ff7b72; }
       @media (prefers-color-scheme: dark) { :root:not(.theme-light) .find { color: #ff0000; } }`,
      false,
    );
    expect(missingTwins(drifted)).toHaveLength(2);

    const systemOnly = rulesOf("@media (prefers-color-scheme: dark) { :root:not(.theme-light) .find { color: #ff7b72; } }", false);
    expect(missingTwins(systemOnly)).toHaveLength(1);

    const chosenLight = rulesOf(".theme-light .find { color: #c41e3a; } .find { color: #000; }", false);
    expect(missingTwins(chosenLight)).toEqual([]);
  });

  it("is said alike by every stylesheet and component of the app", async () => {
    const { readFileSync, readdirSync } = await vi.importActual<Fs>("node:fs");
    const files = readdirSync("src", { recursive: true })
      .map((file) => file.split("\\").join("/"))
      .filter((file) => /\.(css|vue)$/.test(file) && !file.startsWith("prototype/"));
    expect(files.length, "the sources are found").toBeGreaterThan(50);

    const missing: string[] = [];
    let chosenDark = 0;
    for (const file of files) {
      const rules = rulesOf(readFileSync(`src/${file}`, "utf8"), file.endsWith(".vue"));
      chosenDark += rules.filter((r) => !r.systemDark && CHOSEN_DARK.test(r.selector)).length;
      for (const line of missingTwins(rules)) missing.push(`src/${file}: ${line}`);
    }
    // The check does not pass for lack of anything to check.
    expect(chosenDark, "rules for chosen dark are found").toBeGreaterThan(10);
    expect(missing).toEqual([]);
  });
});
