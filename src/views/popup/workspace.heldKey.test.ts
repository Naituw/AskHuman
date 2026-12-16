import { beforeAll, describe, expect, it, vi } from "vitest";

// The key beside an option while the modifier is held in the persistent window (docs/specs/persistent-popup-inbox.md D137):
// it turns accent-coloured, and nothing else about it changes.
const css = { popup: "", workspace: "" };
beforeAll(async () => {
  // Vitest hands CSS imports an empty string, so the sources are read from disk.
  const { readFileSync } = await vi.importActual<{ readFileSync(path: string, encoding: "utf8"): string }>("node:fs");
  css.popup = readFileSync("src/views/popup/popup.css", "utf8");
  css.workspace = readFileSync("src/views/popup/workspace.css", "utf8");
});

const rule = (source: string, selector: string) => {
  const start = source.indexOf(`${selector} {`);
  expect(start, `${selector} is in the stylesheet`).toBeGreaterThanOrEqual(0);
  return source.slice(start, source.indexOf("}", start));
};
// These selectors are chains of classes alone, so counting the classes is counting the specificity.
const classes = (selector: string) => (selector.match(/\.[\w-]+/g) ?? []).length;

describe("the key beside an option while the modifier is held in the persistent window", () => {
  const POPUP_HELD = ".popup.cmd-held .option .opt-sc";
  const WORKSPACE_HELD = ".inbox-workspace .popup.cmd-held .option .opt-sc";

  it("meets a popup rule that fills the key like a keycap, which this flat key has no room for", () => {
    // Should the popup stop filling the key, the rule below is dead weight and can go with it.
    expect(rule(css.popup, POPUP_HELD)).toMatch(/background:/);
  });

  it("is only recoloured: the fill comes off, and the rule that takes it off outranks the popup's whichever sheet loads last", () => {
    expect(rule(css.workspace, WORKSPACE_HELD)).toContain("background:none");
    expect(classes(WORKSPACE_HELD)).toBeGreaterThan(classes(POPUP_HELD));
    expect(rule(css.workspace, ".inbox-workspace .cmd-held .option .opt-sc, .inbox-workspace .option.selected .opt-sc"))
      .toContain("color:var(--accent)");
  });
});
