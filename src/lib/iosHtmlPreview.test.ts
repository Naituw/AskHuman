// @vitest-environment jsdom
/**
 * The phone draws an inline ```html preview with `ios/AskHuman/Resources/WebMarkdown/render.js`, a classic script of its
 * own. Here the real script runs in jsdom (without the app behind it: the frame then carries its document as a data
 * URL) and the document it hands to the page is read back.
 */
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import markdownHtmlScript from "../../ios/AskHuman/Resources/WebMarkdown/markdownHtml.js?raw";
import markdownItScript from "../../ios/AskHuman/Resources/WebMarkdown/markdown-it.min.js?raw";
import renderScript from "../../ios/AskHuman/Resources/WebMarkdown/render.js?raw";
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

function reportHeight(frame: HTMLIFrameElement, height: number): void {
  const data = { type: "ah-html-height", nonce: nonceOf(documentOf(frame)), height };
  const event = new MessageEvent("message", { data });
  Object.defineProperty(event, "source", { value: frame.contentWindow });
  window.dispatchEvent(event);
}

const autoFrame = (): HTMLIFrameElement => document.querySelector(".html-preview-block iframe") as HTMLIFrameElement;

beforeEach(() => {
  document.body.innerHTML = "";
});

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
    expect(last(sent.expand)).toEqual({ kind: "html", title: "HTML preview", text: "<p>2</p>\n", blockIndex: 2 });
  });

  it("opens the full-screen view in the element tool for Annotate, and copies the source for Copy", () => {
    const page = boot();
    page.AH.render(fence("html preview", "<p>hello</p>"), { dark: false, allowsHtmlAnnotations: true });
    const [, annotate, , copy] = buttonsOf(blocksOf()[0]);
    annotate.click();
    expect(last(sent.expand)).toEqual({ kind: "html", title: "HTML preview", text: "<p>hello</p>\n", blockIndex: 0, initialTool: "element" });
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
  it("keeps the card look it always had, with the tokens added", () => {
    const page = boot();
    page.AH.render(fence("html", "<p>hello</p>"), { dark: false });
    const block = document.querySelector(".html-code-block") as HTMLElement;
    expect(block.classList.contains("is-seamless")).toBe(false);
    // The page toggles on the Preview button of the block's bar.
    const buttons = block.querySelectorAll<HTMLButtonElement>(".blk-bar button");
    const preview = [...buttons].find(b => b.getAttribute("aria-label") === "Preview HTML");
    expect(preview).toBeTruthy();
    preview?.click();
    const frame = block.querySelector("iframe") as HTMLIFrameElement;
    const doc = documentOf(frame);
    expect(doc).toContain(":where(body){display:flow-root;margin:0;padding:12px;}");
    expect(doc).toContain("color:var(--ah-text)");
    expect(doc).toContain("--background: #ffffff;");
    reportHeight(frame, 9000);
    expect(frame.style.height).toBe("520px");
  });
});
