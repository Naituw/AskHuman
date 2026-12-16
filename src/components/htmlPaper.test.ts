import { beforeAll, describe, expect, it, vi } from "vitest";

// The frame of an html page that is drawn the way it was written (docs/specs/html-annotations.md H13): paper behind it
// like a browser tab, so what the page leaves unset is black text on white whatever the window's theme. The paper is
// white until the page reports the canvas its own colour scheme gives it (the frame's inline `background-color`, set by
// the host; see the canvas tests of HtmlSandboxFrame and MarkdownContent), because a transparent window paints no canvas
// of its own for a frame. The stylesheet must therefore never make the paper `Canvas` or transparent for such a frame:
// the message declares its scheme on `.markdown-body` and the frame inherits it, which would back a page that declares
// no scheme with the dark canvas and leave its black text on black.
// A seamless page (an auto preview inside a message) has no paper: the message shows through it.
const css = { controls: "", frame: "" };

beforeAll(async () => {
  // Vitest hands CSS imports an empty string, so the sources are read from disk.
  const { readFileSync } = await vi.importActual<{ readFileSync(path: string, encoding: "utf8"): string }>("node:fs");
  css.controls = readFileSync("src/styles/controls.css", "utf8");
  css.frame = readFileSync("src/components/HtmlSandboxFrame.vue", "utf8");
});

const rule = (source: string, selector: string) => {
  const start = source.indexOf(`\n${selector} {`);
  expect(start, `${selector} is in the stylesheet`).toBeGreaterThanOrEqual(0);
  return source.slice(start, source.indexOf("}", start));
};
// These selectors are chains of classes alone, so counting the classes is counting the specificity.
const classes = (selector: string) => (selector.match(/\.[\w-]+/g) ?? []).length;

describe("the paper behind an html page", () => {
  const CARD = ".html-preview-frame";
  const SEAMLESS = ".html-preview-block.is-seamless .html-preview-frame";

  it("is white behind the attachment panel's frame until the page reports its canvas", () => {
    expect(rule(css.frame, ".html-sandbox-frame")).toMatch(/background:\s*#fff;/);
  });

  it("is white behind the frame of a card until the page reports its canvas", () => {
    expect(rule(css.controls, CARD)).toMatch(/background:\s*#fff;/);
  });

  it("is taken away from a seamless page, and the rule that does it outranks the card's", () => {
    expect(rule(css.controls, SEAMLESS)).toMatch(/background:\s*transparent;/);
    expect(classes(SEAMLESS)).toBeGreaterThan(classes(CARD));
  });

  it("is taken away from the seamless page of the panel too, where the expanded view of an automatic preview is", () => {
    const PANEL = ".html-sandbox-frame";
    const SEAMLESS_PANEL = ".html-sandbox-frame.is-seamless";
    expect(rule(css.frame, SEAMLESS_PANEL)).toMatch(/background:\s*transparent;/);
    expect(classes(SEAMLESS_PANEL)).toBeGreaterThan(classes(PANEL));
  });
});
