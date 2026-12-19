// @vitest-environment jsdom
/**
 * The phone draws an inline ```html preview with `ios/AskHuman/Resources/WebMarkdown/render.js`, a classic script of its
 * own. Here the real script runs in jsdom (without the app behind it: the frame then carries its document as a data
 * URL) and the document it hands to the page is read back.
 */
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import markdownHtmlScript from "../../ios/AskHuman/Resources/WebMarkdown/markdownHtml.js?raw";
import markdownItScript from "../../ios/AskHuman/Resources/WebMarkdown/markdown-it.min.js?raw";
import renderScript from "../../ios/AskHuman/Resources/WebMarkdown/render.js?raw";
import htmlPageLook from "../../ios/Packages/AskHumanKit/Sources/AHProtocol/HtmlPageLook.swift?raw";
import { sandboxTokenDeclarations, type SandboxHostTokens } from "./htmlSandboxTokens";

interface PageWindow extends Window {
  AH: { render(source: string, options?: Record<string, unknown>): number };
  markdownit?: unknown;
  AHMarkdownHtml?: unknown;
}

function boot(dark = false): PageWindow {
  const page = window as unknown as PageWindow;
  document.body.innerHTML = '<div id="content" class="markdown-body"></div>';
  Object.defineProperty(window, "matchMedia", {
    configurable: true,
    writable: true,
    value: (query: string) => ({
      matches: dark && query.includes("dark"),
      media: query,
      addEventListener() {},
      removeEventListener() {},
    }),
  });
  new Function(markdownItScript).call(window);
  new Function(`${markdownHtmlScript}\nwindow.AHMarkdownHtml = AHMarkdownHtml;`)();
  new Function(renderScript).call(window);
  return page;
}

const fence = (info: string, source: string): string => `\`\`\`${info}\n${source}\n\`\`\``;

/** The document a frame was built with (the page puts it in the frame as a data URL when the app is not there). */
function documentOf(frame: HTMLIFrameElement): string {
  const url = frame.getAttribute("src") ?? "";
  const encoded = /^data:text\/html;charset=UTF-8;base64,(.*)$/.exec(url)?.[1];
  expect(encoded, "the frame carries its document").toBeTruthy();
  // The document is UTF-8 text in base64 (atob gives the bytes back as a string of Latin-1 characters).
  const binary = atob(encoded as string);
  return new TextDecoder().decode(Uint8Array.from(binary, ch => ch.charCodeAt(0)));
}

function nonceOf(doc: string): string {
  const nonce = /var N="([^"]+)"/.exec(doc)?.[1];
  expect(nonce, "the bridge knows its nonce").toBeTruthy();
  return nonce as string;
}

/** What the page says to the host from inside its frame (the host listens on the window and checks the source). */
function tell(frame: HTMLIFrameElement, data: Record<string, unknown>): void {
  const event = new MessageEvent("message", { data: { nonce: nonceOf(documentOf(frame)), ...data } });
  Object.defineProperty(event, "source", { value: frame.contentWindow });
  window.dispatchEvent(event);
}

function reportHeight(frame: HTMLIFrameElement, height: number): void {
  tell(frame, { type: "ah-html-height", height });
}

const autoFrame = (): HTMLIFrameElement => document.querySelector(".html-preview-block iframe") as HTMLIFrameElement;

beforeEach(() => {
  document.body.innerHTML = "";
  document.body.style.fontSize = "";
});

// Read the Swift palette and interpolate its declaration array without requiring Swift on desktop test hosts.
function swiftPaperTokens(dark: boolean): string {
  const source = htmlPageLook.split("public static func tokenDeclarations")[1];
  const values = new Map<string, string>();
  for (const [, name, night, day] of source.matchAll(/let (\w+) = dark \? "([^"]+)" : "([^"]+)"/g)) {
    values.set(name, dark ? night : day);
  }
  values.set("size", /var size = "([^"]+)"/.exec(source)![1]);
  const [, template, separator, suffix] = /return \[([\s\S]*?)\]\.joined\(separator: "([^"]+)"\) \+ "([^"]+)"/.exec(source)!;
  const expanded = template.replace(/\\\((\w+)\)/g, (_, name) => values.get(name) ?? "").replace(/,\s*$/, "");
  const declarations: string[] = JSON.parse("[" + expanded + "]");
  expect(declarations).toHaveLength(37);
  return declarations.join(separator) + suffix;
}

describe("an auto html preview on the phone", () => {
  it("is seamless: transparent page in the message's own type and colours, a paint gutter around it", () => {
    const page = boot();
    page.AH.render(`before\n\n${fence("html preview", "<p>hello</p>")}\n\nafter`, { dark: false });
    const block = document.querySelector(".html-preview-block") as HTMLElement;
    expect(block.classList.contains("is-seamless")).toBe(true);
    const doc = documentOf(autoFrame());
    expect(doc).toContain(":where(html,body){background:transparent;color:var(--foreground);font-family:var(--font-sans);font-size:var(--font-size-base)");
    expect(doc).toContain(":where(html){overflow-y:hidden;}");
    expect(doc).toContain(":where(body){display:flow-root;margin:0;padding:5px;}");
    expect(doc).toContain(":where(a){color:var(--link);}");
    // The page keeps the look of the app's own: no card padding, no card colours.
    expect(doc).not.toContain("padding:12px");
    expect(doc).not.toContain("var(--ah-text)");
  });

  it("gives the page the host tokens, and leaves the existing --ah-* ones as they were", () => {
    const page = boot();
    page.AH.render(fence("html preview", "<p>hello</p>"), { dark: false });
    const doc = documentOf(autoFrame());
    expect(doc).toContain("--background: #ffffff;");
    expect(doc).toContain("--viz-series-1: #007aff;");
    expect(doc).toContain("--font-size-base: ");
    expect(doc).toContain("--ah-accent:#007aff;");
  });

  it("measures the page's type scale from the message text it sits in", () => {
    const page = boot();
    document.body.style.fontSize = "19px";
    page.AH.render(fence("html preview", "<p>hello</p>"), { dark: false });
    expect(documentOf(autoFrame())).toContain("--font-size-base: 19px;");
  });

  it("takes the dark palette for a dark phone", () => {
    const page = boot(true);
    page.AH.render(fence("html preview", "<p>hello</p>"), { dark: true });
    const doc = documentOf(autoFrame());
    expect(doc).toContain("color-scheme:dark");
    expect(doc).toContain("--background: #1c1c1e;");
    expect(doc).toContain("--viz-series-1: #0a84ff;");
  });

  it.each([false, true])("matches Swift paper's complete default declarations (dark = %s)", dark => {
    boot(dark).AH.render(fence("html preview", "<p>hello</p>"), { dark });
    const root = /:root\{[^}]*? (--background: [^}]+)\}/.exec(documentOf(autoFrame()))![1];
    expect(swiftPaperTokens(dark)).toBe(root);
  });

  it("declares the same custom properties as the Mac popup, to the same values", () => {
    for (const dark of [false, true]) {
      const page = boot(dark);
      page.AH.render(fence("html preview", "<p>hello</p>"), { dark });
      const doc = documentOf(autoFrame());
      const theme = dark ? "dark" : "light";
      const declared = new Map<string, string>();
      const root = new RegExp(`:root\\{color-scheme:${theme};[^}]*? (--background: [^}]+)\\}`).exec(doc)?.[1] ?? "";
      for (const part of root.split("; ")) {
        const [name, ...value] = part.replace(/;$/, "").split(": ");
        declared.set(name, value.join(": "));
      }
      expect(declared.size, "the declarations were found in the document").toBeGreaterThan(30);
      // Read the Mac's declarations back through the phone's own values: if the template or the system palette of the
      // two drifted apart, the strings differ.
      const value = (name: string): string => declared.get(name) ?? "";
      const host: SandboxHostTokens = {
        bg: value("--background"),
        surface: value("--background"),
        text: value("--foreground"),
        textSecondary: value("--muted-foreground"),
        link: value("--link"),
        border: value("--border"),
        controlBorder: value("--input"),
        cardBg: value("--card"),
        bgElevated: value("--secondary"),
        accent: value("--primary"),
        orange: value("--viz-series-2"),
        green: value("--viz-series-3"),
        greenInk: value("--green"),
        purple: value("--purple"),
        teal: value("--viz-series-6"),
        fontSans: value("--font-sans"),
        fontMono: value("--font-mono"),
        fontSize: value("--font-size-base"),
        radiusSm: value("--radius-sm"),
        radius: value("--radius"),
        radiusLg: value("--radius-lg"),
      };
      const names = [...declared.keys()];
      expect(names).toEqual(sandboxTokenDeclarations(theme, host).split("; ").map(p => p.split(": ")[0]));
      expect(`${[...declared].map(([n, v]) => `${n}: ${v}`).join("; ")};`).toBe(sandboxTokenDeclarations(theme, host));
    }
  });

  it("grows with the page up to 1600px and shrinks to as little as 24px", () => {
    const page = boot();
    page.AH.render(fence("html preview", "<p>hello</p>"), { dark: false });
    const frame = autoFrame();
    reportHeight(frame, 340);
    expect(frame.style.height).toBe("340px");
    reportHeight(frame, 9000);
    expect(frame.style.height).toBe("1600px");
    reportHeight(frame, 5);
    expect(frame.style.height).toBe("24px");
  });

  it("starts a page that is drawn again at the height it had", () => {
    const page = boot();
    const source = fence("html preview", "<p>a page that was drawn before</p>");
    page.AH.render(source, { dark: false });
    reportHeight(autoFrame(), 412);
    page.AH.render(source, { dark: true });
    expect(autoFrame().style.height).toBe("412px");
  });

  it("lets the page scroll in its block only once it is taller than the block can grow", () => {
    const page = boot();
    page.AH.render(fence("html preview", "<p>hello</p>"), { dark: false });
    expect(documentOf(autoFrame())).toContain('document.documentElement.style.overflowY=h>1600?"auto":"hidden";');
  });
});

/**
 * An auto preview carries the same kind of bar as the other blocks of a message; `style.css` makes it a quiet line above
 * the page (no card, nothing floating). Here the app is a few recording handlers.
 */
describe("the bar of an auto html preview on the phone", () => {
  let sent: Record<string, unknown[]>;

  beforeEach(() => {
    sent = {};
    // Only the handlers the buttons reach: with `registerHtml` the page would hand its documents to the app, which is
    // not here.
    const handler = (name: string) => ({ postMessage: (body: unknown) => (sent[name] ??= []).push(body) });
    (window as unknown as { webkit: unknown }).webkit = {
      messageHandlers: { expand: handler("expand"), copy: handler("copy"), height: handler("height") },
    };
  });

  afterEach(() => {
    delete (window as unknown as { webkit?: unknown }).webkit;
  });

  const last = <T,>(list: T[] | undefined): T | undefined => list?.[list.length - 1];
  const blocksOf = (): HTMLElement[] => [...document.querySelectorAll<HTMLElement>(".html-preview-block")];
  const buttonsOf = (block: HTMLElement): HTMLButtonElement[] => [...block.querySelectorAll<HTMLButtonElement>(".blk-bar > button")];
  const labelsOf = (block: HTMLElement): Array<string | null> => buttonsOf(block).map(b => b.getAttribute("aria-label"));
  const threePreviews = [0, 1, 2].map(i => fence("html preview", `<p>${i}</p>`)).join("\n\n");

  it("is a line above the page: the caption, then source, annotate, expand and copy", () => {
    const page = boot();
    page.AH.render(fence("html preview", "<p>hello</p>"), { dark: false, allowsHtmlAnnotations: true });
    const block = blocksOf()[0];
    const bar = block.querySelector(".blk-bar") as HTMLElement;
    expect(block.firstElementChild).toBe(bar);
    expect(bar.querySelector("span")?.textContent).toBe("HTML preview");
    expect(labelsOf(block)).toEqual(["Show HTML source", "Annotate", "Expand", "Copy"]);
    expect(block.classList.contains("is-seamless")).toBe(true);
    expect(block.classList.contains("has-bar")).toBe(true);
  });

  it("is on every one of a run of previews, and each asks for its own", () => {
    const page = boot();
    page.AH.render(threePreviews, { dark: false, allowsHtmlAnnotations: true });
    const blocks = blocksOf();
    expect(blocks).toHaveLength(3);
    blocks.forEach(block => expect(labelsOf(block)).toEqual(["Show HTML source", "Annotate", "Expand", "Copy"]));
    buttonsOf(blocks[2])[2].click();
    expect(last(sent.expand)).toMatchObject({ kind: "html", title: "HTML preview", text: "<p>2</p>\n", blockIndex: 2 });
  });

  // The expanded view of an automatic preview is the page the message shows, larger (docs/specs/html-annotations.md H14):
  // the reader is told which look to give it, with the very variables the message published and the scheme they were
  // read in, so a page written for the app's theme stays readable there.
  describe("the full-screen view of an automatic preview", () => {
    const expandOf = (dark: boolean, press: (buttons: HTMLButtonElement[]) => void) => {
      const page = boot(dark);
      page.AH.render(fence("html preview", "<p>hello</p>"), { dark, allowsHtmlAnnotations: true });
      press(buttonsOf(blocksOf()[0]));
      return last(sent.expand) as Record<string, unknown>;
    };

    for (const dark of [false, true]) {
      it(`keeps the app's look from the expand button and from Annotate, in the ${dark ? "dark" : "light"} theme`, () => {
        for (const press of [
          (buttons: HTMLButtonElement[]) => buttons[2].click(),
          (buttons: HTMLButtonElement[]) => buttons[1].click(),
        ]) {
          const expand = expandOf(dark, press);
          expect(expand).toMatchObject({ kind: "html", text: "<p>hello</p>\n", blockIndex: 0, preview: "auto", dark });
          const tokens = String(expand.tokens);
          for (const name of ["--background", "--foreground", "--font-size-base", "--viz-series-1", "--link"]) {
            expect(tokens, name).toContain(`${name}:`);
          }
          // Plain declarations only: nothing that could close the style it is written into.
          expect(tokens).not.toMatch(/[<>{}\\]|\/\*/);
        }
      });
    }
  });

  it("opens the full-screen view in the element tool for Annotate, and copies the source for Copy", () => {
    const page = boot();
    page.AH.render(fence("html preview", "<p>hello</p>"), { dark: false, allowsHtmlAnnotations: true });
    const [, annotate, , copy] = buttonsOf(blocksOf()[0]);
    annotate.click();
    expect(last(sent.expand)).toMatchObject({ kind: "html", title: "HTML preview", text: "<p>hello</p>\n", blockIndex: 0, initialTool: "element" });
    copy.click();
    expect(last(sent.copy)).toBe("<p>hello</p>\n");
  });

  it("turns a preview to its source and back, and says so on the button", () => {
    const page = boot();
    page.AH.render(fence("html preview", "<p>hello</p>"), { dark: false });
    const block = blocksOf()[0];
    const toggle = buttonsOf(block)[0];
    expect(toggle.getAttribute("aria-pressed")).toBe("false");
    toggle.click();
    expect(block.classList.contains("show-source")).toBe(true);
    expect(toggle.getAttribute("aria-pressed")).toBe("true");
    expect(toggle.getAttribute("aria-label")).toBe("Show HTML preview");
    toggle.click();
    expect(block.classList.contains("show-source")).toBe(false);
    expect(toggle.getAttribute("aria-label")).toBe("Show HTML source");
  });

  it("starts the fifth preview of a message as source, and draws it when its source button is turned off", () => {
    const page = boot();
    const five = Array.from({ length: 5 }, (_, i) => fence("html preview", `<p>${i}</p>`)).join("\n\n");
    page.AH.render(five, { dark: false });
    const blocks = blocksOf();
    expect(blocks.map(b => b.classList.contains("show-source"))).toEqual([false, false, false, false, true]);
    expect(blocks[4].querySelector("iframe")).toBeNull();
    expect(blocks[4].querySelector(".html-preview-status")).not.toBeNull();
    const toggle = buttonsOf(blocks[4])[0];
    expect(toggle.getAttribute("aria-pressed")).toBe("true");
    toggle.click();
    expect(blocks[4].querySelector("iframe")).not.toBeNull();
    expect(blocks[4].querySelector(".html-preview-status")).toBeNull();
  });

  it("shows the number of notes on Annotate, and has no Annotate while there is nothing to annotate with", () => {
    const page = boot();
    page.AH.render(threePreviews, { dark: false, allowsHtmlAnnotations: false, htmlAnnotationCounts: { "1": 3 } });
    const [first, second] = blocksOf();
    const annotate = (block: HTMLElement) => block.querySelector<HTMLButtonElement>(".html-annotate-btn") as HTMLButtonElement;
    // Annotating is not allowed: only a preview that already has notes keeps the button, to read them.
    expect(annotate(first).hidden).toBe(true);
    expect(annotate(second).hidden).toBe(false);
    expect(annotate(second).getAttribute("aria-label")).toBe("Annotate (3)");
    expect(annotate(second).querySelector(".blk-btn-badge")?.textContent).toBe("3");
    expect(annotate(second).classList.contains("has-count")).toBe(true);
  });

  it("is only in the page: nothing is told to the app to float over a preview", () => {
    const page = boot();
    page.AH.render(threePreviews, { dark: false, allowsHtmlAnnotations: true });
    expect(Object.keys(sent).filter(name => name !== "height")).toEqual([]);
  });
});

describe("a manual html block on the phone", () => {
  /** Opens the preview of the one html block of the message and returns its frame. */
  function openCard(dark: boolean): HTMLIFrameElement {
    const page = boot(dark);
    page.AH.render(fence("html", "<p>hello</p>"), { dark });
    const block = document.querySelector(".html-code-block") as HTMLElement;
    expect(block.classList.contains("is-seamless")).toBe(false);
    // The page toggles on the Preview button of the block's bar.
    const buttons = block.querySelectorAll<HTMLButtonElement>(".blk-bar button");
    const preview = [...buttons].find(b => b.getAttribute("aria-label") === "Preview HTML");
    expect(preview).toBeTruthy();
    preview?.click();
    return block.querySelector("iframe") as HTMLIFrameElement;
  }

  /** The theme `<style>` the page injects ahead of the author's own markup (the find and annotator scripts come after it). */
  const themeStyleOf = (doc: string): string => /<style>([\s\S]*?)<\/style>/.exec(doc)?.[1] ?? "";

  // docs/specs/html-annotations.md H14: the full-screen view of a card is told nothing about the app's look, so the
  // reader draws the page the way it drew the card.
  it("is opened full screen as a page as it was written: nothing is said about the app's look", () => {
    const expand: unknown[] = [];
    (window as unknown as { webkit: unknown }).webkit = {
      messageHandlers: { expand: { postMessage: (body: unknown) => expand.push(body) }, copy: { postMessage() {} }, height: { postMessage() {} } },
    };
    try {
      openCard(true);
      const block = document.querySelector(".html-code-block") as HTMLElement;
      const button = [...block.querySelectorAll<HTMLButtonElement>(".blk-bar button")].find(b => b.getAttribute("aria-label") === "Expand");
      expect(button).toBeTruthy();
      button?.click();
      expect(expand).toEqual([{ kind: "html", title: "HTML preview", text: "<p>hello</p>\n", blockIndex: 0 }]);
    } finally {
      delete (window as unknown as { webkit?: unknown }).webkit;
    }
  });

  it("keeps the card's spacing and height limits, with the tokens added", () => {
    const frame = openCard(false);
    const doc = documentOf(frame);
    expect(themeStyleOf(doc)).toContain(":where(body){display:flow-root;margin:0;padding:12px;}");
    expect(doc).toContain("--background: #ffffff;");
    reportHeight(frame, 9000);
    expect(frame.style.height).toBe("520px");
  });

  // docs/specs/html-annotations.md H13: a page that leaves its text or background unset gets the browser's black on
  // white whatever the phone's theme, and a page with a scheme of its own is drawn in it.
  for (const dark of [false, true]) {
    it(`is drawn the way it was written on a ${dark ? "dark" : "light"} phone: no scheme and no colours of ours`, () => {
      const doc = documentOf(openCard(dark));
      const style = themeStyleOf(doc);
      expect(style).not.toContain("color-scheme");
      expect(style).not.toMatch(/(^|[;{}])color:/);
      // `--background` is a token the page may read; a `background` property would be the app painting for the page.
      expect(style).not.toMatch(/(^|[^-\w])background(-color)?\s*:/);
      expect(style).not.toContain(":where(a)");
      expect(doc).not.toContain('<meta name="color-scheme"');
      // The theme is still there for a page that asks for it.
      expect(style).toContain(dark ? "--ah-text:rgba(255,255,255,0.92);" : "--ah-text:rgba(29,29,31,0.92);");
      expect(style).toContain(dark ? "--background: #1c1c1e;" : "--background: #ffffff;");
    });
  }

  // The web view of the message is transparent, so the browser paints no canvas for the frame. The page tells the
  // canvas its own scheme gives it and the host backs the frame with that colour.
  describe("the paper behind the card", () => {
    const say = tell;

    it("is white until the page tells its canvas, then that colour", () => {
      const frame = openCard(true);
      expect(documentOf(frame)).toContain("ah-html-canvas");
      expect(frame.style.backgroundColor).toBe("");
      say(frame, { type: "ah-html-canvas", color: "rgb(30, 30, 30)" });
      expect(frame.style.backgroundColor).toBe("rgb(30, 30, 30)");
      say(frame, { type: "ah-html-canvas", color: "rgb(255, 255, 255)" });
      expect(frame.style.backgroundColor).toBe("rgb(255, 255, 255)");
    });

    it("takes nothing from another document and nothing that is not a plain colour", () => {
      const frame = openCard(true);
      say(frame, { type: "ah-html-canvas", nonce: "forged", color: "rgb(30, 30, 30)" });
      expect(frame.style.backgroundColor).toBe("");
      for (const color of ["url(https://example.com/x.png)", "red", "rgb(1, 2, 3); position: fixed", "rgb(300, 0, 0)", 30, undefined]) {
        say(frame, { type: "ah-html-canvas", color });
        expect(frame.style.backgroundColor, String(color)).toBe("");
      }
    });

    it("goes back to white when the page tells something that is no colour", () => {
      const frame = openCard(true);
      say(frame, { type: "ah-html-canvas", color: "rgb(30, 30, 30)" });
      say(frame, { type: "ah-html-canvas", color: "not a colour" });
      expect(frame.style.backgroundColor).toBe("");
    });

    it("is never painted for an auto preview, which has no paper of its own", () => {
      const page = boot(true);
      page.AH.render(fence("html preview", "<p>hello</p>"), { dark: true });
      const frame = autoFrame();
      expect(documentOf(frame)).not.toContain("ah-html-canvas");
      say(frame, { type: "ah-html-canvas", color: "rgb(30, 30, 30)" });
      expect(frame.style.backgroundColor).toBe("");
    });

    /** Runs the bridge of a card against a stand-in page and returns what the page said to the host. */
    function runBridge(doc: string, page: { readyState: "loading" | "complete"; canvas: string }) {
      const script = /<script>(\(function\(\)\{"use strict";var N=[\s\S]*?)<\/script>/.exec(doc)?.[1];
      expect(script, "the document carries its bridge").toBeTruthy();
      const said: unknown[] = [];
      const documentListeners: Array<() => void> = [];
      const schemeListeners: Array<() => void> = [];
      const set: Record<string, string[]> = {};
      const probe = { style: { setProperty: (name: string, value: string, priority: string) => { set[name] = [value, priority]; } } };
      const root = { children: [] as unknown[], setAttribute() {}, appendChild(child: unknown) { this.children.push(child); }, removeChild(child: unknown) { this.children = this.children.filter(c => c !== child); } };
      const fakeDocument = {
        readyState: page.readyState,
        documentElement: root,
        createElement: () => probe,
        addEventListener: (type: string, listener: () => void) => { if (type === "DOMContentLoaded") documentListeners.push(listener); },
      };
      const fakeWindow = {
        parent: { postMessage: (message: unknown) => { said.push(message); } },
        addEventListener: () => {},
      };
      new Function("window", "document", "getComputedStyle", "matchMedia", "setTimeout", script as string)(
        fakeWindow,
        fakeDocument,
        () => ({ color: page.canvas, marginTop: "0", marginBottom: "0" }),
        () => ({ addEventListener: (_type: string, listener: () => void) => { schemeListeners.push(listener); } }),
        () => 0,
      );
      return {
        said,
        set,
        root,
        parsed: () => { for (const listener of documentListeners.splice(0)) listener(); },
        schemeChanged: () => { for (const listener of schemeListeners) listener(); },
      };
    }

    it("has the page tell the canvas of its scheme once it is parsed, and again when the phone's scheme changes it", () => {
      const page = { readyState: "loading" as const, canvas: "rgb(255, 255, 255)" };
      const doc = documentOf(openCard(false));
      const nonce = nonceOf(doc);
      const bridge = runBridge(doc, page);
      expect(bridge.said).toEqual([]);

      bridge.parsed();
      expect(bridge.said).toEqual([{ type: "ah-html-canvas", nonce, color: "rgb(255, 255, 255)" }]);
      // The probe asks for `Canvas` in a way the page's own rules cannot recolour, and leaves nothing behind.
      expect(bridge.set.color).toEqual(["Canvas", "important"]);
      expect(bridge.set.display).toEqual(["none", "important"]);
      expect(bridge.root.children).toEqual([]);

      bridge.schemeChanged();
      expect(bridge.said).toHaveLength(1);
      page.canvas = "rgb(30, 30, 30)";
      bridge.schemeChanged();
      expect(bridge.said).toEqual([
        { type: "ah-html-canvas", nonce, color: "rgb(255, 255, 255)" },
        { type: "ah-html-canvas", nonce, color: "rgb(30, 30, 30)" },
      ]);
    });
  });
});

describe("the frame of a manual html block on the phone", () => {
  let styleSheet = "";
  beforeAll(async () => {
    // Vitest hands CSS imports an empty string, so the stylesheet is read from disk.
    const { readFileSync } = await vi.importActual<{ readFileSync(path: string, encoding: "utf8"): string }>("node:fs");
    styleSheet = readFileSync("ios/AskHuman/Resources/WebMarkdown/style.css", "utf8");
  });

  const css = (selector: string): string => {
    const start = styleSheet.indexOf(`\n${selector} {`);
    expect(start, `${selector} is in the stylesheet`).toBeGreaterThanOrEqual(0);
    return styleSheet.slice(start, styleSheet.indexOf("}", start));
  };

  it("is on white paper until the page tells its canvas, and the frame of a seamless page on nothing", () => {
    // Never `Canvas` or transparent for a card: this web view is transparent, so the browser paints no canvas for the
    // frame, and the message declares its scheme on `.markdown-body`, which the frame inherits; that would back a page
    // that declares no scheme with the dark canvas and leave its black text on black. The page's own report (inline
    // `background-color`) is what backs a page of a dark scheme.
    expect(css(".html-preview-frame")).toMatch(/background:\s*#fff;/);
    expect(css(".html-preview-block.is-seamless .html-preview-frame")).toMatch(/background:\s*transparent;/);
  });
});
