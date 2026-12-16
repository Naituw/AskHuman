import { beforeAll, describe, expect, it, vi } from "vitest";

// Vitest hands CSS imports an empty string, so the stylesheets are read from disk.
let shell = "";
let badge = "";
let marks = "";
/** The style of the sidebar's list, which lives in the component. */
let list = "";
beforeAll(async () => {
  const { readFileSync } = await vi.importActual<{ readFileSync(path: string, encoding: "utf8"): string }>("node:fs");
  shell = readFileSync("src/views/console/shell.css", "utf8");
  badge = readFileSync("src/views/setup/brandBadge.css", "utf8");
  marks = readFileSync("src/components/sessionMarks.css", "utf8");
  const sidebar = readFileSync("src/views/console/Sidebar.vue", "utf8");
  list = sidebar.slice(sidebar.indexOf("<style scoped>"), sidebar.lastIndexOf("</style>"));
  expect(list, "Sidebar.vue has a style block").not.toBe("");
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

describe("the list of the sidebar", () => {
  it("lays the text that is only for a screen reader out against its own row, inside the list that scrolls", () => {
    // That text is absolute, so its frame is the nearest ancestor that is positioned. With a row that is not, the frame was the
    // sidebar, outside the list: the text was not clipped by the list, and it made the whole page scrollable, so that a wheel
    // gesture at the end of the list moved the window's content.
    expect(ruleOf(list, ".sr-only")).toContain("position: absolute");
    expect(ruleOf(list, ".sess")).toContain("position: relative");
    expect(ruleOf(list, ".ws-list")).toContain("overflow-y: auto");
  });
});

describe("the heads of the Macs in the list of the sidebar", () => {
  it("are told apart by the room between them, not by a line, as in Rex", () => {
    expect(ruleOf(list, ".dev + .dev")).toContain("margin-top:");
    expect(ruleOf(list, ".dev + .dev")).not.toMatch(/border|box-shadow|outline/);
    expect(ruleOf(list, ".dev-head")).not.toMatch(/border|box-shadow|outline/);
  });

  it("name a Mac one point smaller than the titles of the rows below it, in semibold, as the heads of the hosts are in Rex", () => {
    const sizeOf = (selector: string) => Number(/font-size:\s*(\d+(?:\.\d+)?)px/.exec(ruleOf(list, selector))?.[1]);
    expect(sizeOf(".dev-toggle")).toBe(sizeOf(".sess-title") - 1);
    expect(ruleOf(list, ".dev-toggle")).toContain("font-weight: 600");
    // The icon beside the name is larger than the name, since it stands in the column of the avatars of the rows.
    expect(sizeOf(".dev-icon")).toBeGreaterThan(sizeOf(".sess-title"));
  });

  it("keep the fold control at the end of the head, shown with the pointer or while the Mac is folded", () => {
    expect(ruleOf(list, ".dev-fold")).toContain("opacity: 0");
    expect(list).toMatch(/\.dev-head:is\(:hover, :focus-within\) \.dev-fold,\s*\.dev-head\.folded \.dev-fold \{\s*opacity: 1;/);
  });
});

describe("the edge between the sidebar and the page", () => {
  it("is a handle that takes no room, with a strip across the line that answers the pointer", () => {
    const edge = ruleOf(shell, ".ws-resizer");
    expect(edge).toContain("width: 0");
    expect(edge).toContain("cursor: col-resize");
    expect(edge).toContain("touch-action: none");
    expect(ruleOf(shell, ".ws-resizer::before")).toMatch(/left: -4px;\s*width: 9px/);
  });

  it("paints no state of its own, as on the persistent window: the cursor is all that changes, also while it is dragged", () => {
    expect(ruleOf(shell, ".ws-resizer")).not.toContain("background");
    expect(ruleOf(shell, ".ws-resizer::before")).not.toContain("background");
    expect(shell).not.toContain(".ws-resizer:hover");
    const dragged = ruleOf(shell, ".agent-ws.side-resizing");
    expect(dragged).toContain("cursor: col-resize");
    expect(dragged).toContain("user-select: none");
  });

  it("is where the sidebar ends, whatever the width it was given", () => {
    expect(ruleOf(shell, ".ws-sidebar")).toContain("flex: 0 0 var(--ws-side)");
    expect(shell).toMatch(/\.agent-ws\s*\{[^}]*--ws-side:\s*264px/);
  });
});
