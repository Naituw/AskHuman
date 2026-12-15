import { beforeAll, describe, expect, it, vi } from "vitest";

// Vitest hands CSS imports an empty string, so the stylesheets are read from disk.
let shell = "";
let badge = "";
let marks = "";
beforeAll(async () => {
  const { readFileSync } = await vi.importActual<{ readFileSync(path: string, encoding: "utf8"): string }>("node:fs");
  shell = readFileSync("src/views/console/shell.css", "utf8");
  badge = readFileSync("src/views/setup/brandBadge.css", "utf8");
  marks = readFileSync("src/components/sessionMarks.css", "utf8");
});

/** The text of the rule that opens with `selector`. */
function ruleOf(css: string, selector: string): string {
  const start = css.indexOf(`${selector} {`);
  expect(start, `${selector} is in the stylesheet`).toBeGreaterThanOrEqual(0);
  return css.slice(start, css.indexOf("}", start));
}

describe("keyline round near-black and near-white badges", () => {
  it("is drawn by every badge size the Agent window uses", () => {
    for (const selector of [".brand-badge", ".brand-badge.size-list", ".brand-badge.size-compact", ".brand-badge.size-detail", ".brand-badge.size-nav"]) {
      expect(ruleOf(badge, selector), selector).toContain("0 0 0 var(--nav-keyline-w, 0) var(--nav-keyline, transparent)");
    }
  });

  it("is white on a dark window for dark tiles, and black on a light window for white tiles", () => {
    expect(shell).toContain(".agent-ws { --ws-keyline-dark: transparent; --ws-keyline-light: rgba(0, 0, 0, .26); }");
    expect(ruleOf(shell, ".theme-dark .agent-ws")).toContain("--ws-keyline-dark: rgba(255, 255, 255, .5)");
    expect(ruleOf(shell, ".theme-dark .agent-ws")).toContain("--ws-keyline-light: transparent");
    // The window that follows the system theme says the same.
    expect(shell).toMatch(/prefers-color-scheme: dark\)\s*\{\s*:root:not\(\.theme-light\) \.agent-ws \{ --ws-keyline-dark: rgba\(255, 255, 255, \.5\)/);
  });

  it("gives each shade of tile the keyline of its own shade", () => {
    expect(ruleOf(shell, '.agent-ws .brand-badge[data-shade="dark"]')).toContain("--nav-keyline: var(--ws-keyline-dark)");
    expect(ruleOf(shell, '.agent-ws .brand-badge[data-shade="light"]')).toContain("--nav-keyline: var(--ws-keyline-light)");
  });
});

describe("the short tile of a dense list", () => {
  it("is a quarter wider than its height, which is all that a tile's contents are sized by", () => {
    const rule = ruleOf(badge, ".brand-badge.size-compact");
    expect(rule).toContain("--size: 16px");
    expect(rule).toContain("width: calc(var(--size) * 1.25)");
    expect(rule).not.toMatch(/\bheight:/);
    expect(ruleOf(badge, ".brand-mark")).toContain("var(--size) * var(--mark-scale) * var(--mark-boost, 1)");
  });

  it("carries a smaller corner chip, whose size and ring a tile can set", () => {
    expect(ruleOf(badge, ".brand-badge.size-compact")).toMatch(/--chip-ratio: 0\.4\d*;/);
    expect(ruleOf(badge, ".brand-badge.size-compact")).toContain("--chip-ring: 1px");
    expect(ruleOf(marks, ".session-mark-chip")).toContain("--C: calc(var(--size) * var(--chip-ratio, 0.56))");
    expect(ruleOf(marks, ".session-mark-chip")).toContain("0 0 0 var(--chip-ring, 1.5px)");
  });
});
