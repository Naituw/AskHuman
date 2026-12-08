// @vitest-environment jsdom
import { describe, expect, it, vi } from "vitest";
import desktopScript from "./htmlAnnotatorScript.js?raw";
import iosScript from "../../ios/AskHuman/Resources/HtmlAnnotator/annotator.js?raw";
import {
  buildAnnotatorBootstrap,
  parseAnnotatorSandboxMessage,
  summarizeHtmlEntry,
} from "./htmlAnnotations";

function loadAnnotator(nonce = "test-nonce", isIos = false) {
  const factory = new Function(`${desktopScript}\nreturn initAskHumanHtmlAnnotator;`) as () => (
    cfg: { nonce: string; post: (msg: unknown) => void; isIos: boolean },
  ) => {
    handleCommand: (msg: unknown) => void;
    captureSelection: () => boolean;
    identifyElementLabel: (el: Element) => string;
    buildSemanticSelector: (el: Element) => string;
    buildInlineHtmlSnippet: (el: Element) => string;
    collectAreaMatches: (
      l: number,
      t: number,
      r: number,
      b: number,
    ) => { leaves: Array<{ el: Element; rect: DOMRect }>; container?: string };
    relocateTextQuote: (
      selector: string,
      quote: string,
      prefix?: string,
      suffix?: string,
    ) => Range | null;
  };
  const posted: unknown[] = [];
  const api = factory()({
    nonce,
    post: (msg) => posted.push(msg),
    isIos,
  });
  return { api, posted };
}

function mockRect(el: Element, rect: { left: number; top: number; width: number; height: number }) {
  Object.defineProperty(el, "getBoundingClientRect", {
    configurable: true,
    value: () =>
      ({
        left: rect.left,
        top: rect.top,
        width: rect.width,
        height: rect.height,
        right: rect.left + rect.width,
        bottom: rect.top + rect.height,
        x: rect.left,
        y: rect.top,
        toJSON: () => ({}),
      }) as DOMRect,
  });
}

describe("htmlAnnotatorScript parity & message parsing", () => {
  it("keeps desktop and iOS annotator runtime scripts byte-identical", () => {
    expect(iosScript).toBe(desktopScript);
  });

  it("validates nonce and parses sandbox annotator messages", () => {
    expect(buildAnnotatorBootstrap("abc-123")).toContain('"abc-123"');
    expect(
      parseAnnotatorSandboxMessage(
        {
          type: "ah-html-pick-element",
          nonce: "wrong",
          label: "button",
          selector: "button",
          bbox: { x: 1, y: 2, w: 10, h: 10 },
          anchorRect: { left: 1, top: 2, width: 10, height: 10 },
        },
        "expected",
      ),
    ).toBeNull();

    const picked = parseAnnotatorSandboxMessage(
      {
        type: "ah-html-pick-element",
        nonce: "n1",
        label: 'button "Save"',
        selector: "form > button#save",
        htmlSnippet: '<button id="save">Save</button>',
        bbox: { x: 10, y: 20, w: 80, h: 32 },
        anchorRect: { left: 10, top: 20, width: 80, height: 32 },
        viewport: { width: 720, height: 480 },
      },
      "n1",
    );
    expect(picked).toMatchObject({
      type: "pickElement",
      label: 'button "Save"',
      selector: "form > button#save",
    });

    const area = parseAnnotatorSandboxMessage(
      {
        type: "ah-html-pick-area",
        nonce: "n1",
        bbox: { x: 0, y: 0, w: 100, h: 100 },
        container: "section.pricing",
        elements: Array.from({ length: 8 }, (_, i) => ({
          label: `item ${i}`,
          selector: `p.i${i}`,
        })),
        totalElements: 8,
        anchorRect: { left: 0, top: 0, width: 100, height: 100 },
        viewport: { width: 720, height: 480 },
      },
      "n1",
    );
    expect(area?.type).toBe("pickArea");
    if (area?.type === "pickArea") {
      expect(area.elements).toHaveLength(5);
      expect(area.totalElements).toBe(8);
    }
  });

  it("summarizes html annotation entries for drawer display", () => {
    expect(
      summarizeHtmlEntry({
        number: 1,
        kind: "element",
        label: 'button "Pay"',
        selector: "form > button#pay",
        bbox: { x: 0, y: 0, w: 50, h: 30 },
      }),
    ).toEqual({ title: 'button "Pay"', subtitle: "form > button#pay" });
  });
});

describe("htmlAnnotatorScript runtime DOM behavior", () => {
  it("identifies elements, filters utility/hash classes, and generates React Grab snippets", () => {
    document.body.innerHTML = `
      <main>
        <section class="pricing-grid flex p-4 css-9a8b7c">
          <div class="card">
            <button id="pro-cta" class="btn-primary px-4 py-2 bg-blue-500" style="color:red;padding:99px" onclick="alert(1)">Start Free Trial</button>
            <input type="password" name="secret" value="hunter2" placeholder="Password" />
            <img alt="Arch diagram" src="data:image/png;base64,AAAAABBBBBCCCCC" />
          </div>
        </section>
      </main>
    `;
    const { api } = loadAnnotator("n-id");
    const btn = document.getElementById("pro-cta")!;
    const input = document.querySelector("input")!;
    const img = document.querySelector("img")!;

    expect(api.identifyElementLabel(btn)).toBe('button "Start Free Trial"');
    expect(api.buildSemanticSelector(btn)).toBe("button#pro-cta");
    expect(api.buildSemanticSelector(document.querySelector(".card")!)).toBe(
      "main > section.pricing-grid > div.card",
    );

    const btnSnippet = api.buildInlineHtmlSnippet(btn);
    expect(btnSnippet).toContain('id="pro-cta"');
    expect(btnSnippet).toContain("Start Free Trial");
    expect(btnSnippet).not.toContain("style=");
    expect(btnSnippet).not.toContain("onclick=");

    const inputSnippet = api.buildInlineHtmlSnippet(input);
    expect(inputSnippet).toContain('value="***"');
    expect(inputSnippet).not.toContain("hunter2");

    const imgSnippet = api.buildInlineHtmlSnippet(img);
    expect(imgSnippet).toContain('src="data:..."');
  });

  it("prunes parent containers, orders leaves visually, and computes common container for area selection", () => {
    document.body.innerHTML = `
      <main id="app">
        <section class="pricing-grid">
          <div class="card">
            <h3 class="plan-title">Pro</h3>
            <p class="price">$29/mo</p>
            <button id="buy">Upgrade</button>
          </div>
        </section>
      </main>
    `;
    Object.defineProperty(window, "innerWidth", { configurable: true, value: 800 });
    Object.defineProperty(window, "innerHeight", { configurable: true, value: 600 });

    const section = document.querySelector("section.pricing-grid")!;
    const card = document.querySelector("div.card")!;
    const h3 = document.querySelector("h3")!;
    const p = document.querySelector("p")!;
    const btn = document.getElementById("buy")!;
    mockRect(section, { left: 20, top: 20, width: 760, height: 500 });
    mockRect(card, { left: 40, top: 40, width: 260, height: 220 });
    mockRect(h3, { left: 60, top: 60, width: 120, height: 28 });
    mockRect(p, { left: 60, top: 100, width: 120, height: 24 });
    mockRect(btn, { left: 60, top: 140, width: 140, height: 36 });

    const { api } = loadAnnotator("n-area");
    const { leaves, container } = api.collectAreaMatches(50, 50, 220, 200);
    expect(leaves.map((l) => l.el.tagName)).toEqual(["H3", "P", "BUTTON"]);
    expect(container).toBe("main#app > section.pricing-grid > div.card");
  });

  it("disambiguates duplicate quotes via W3C TextQuoteSelector prefix/suffix", () => {
    document.body.innerHTML = `
      <article>
        <p class="p1">First plan is billed annually with savings.</p>
        <p class="p2">All prices in USD, billed annually with 14-day refund.</p>
      </article>
    `;
    const { api } = loadAnnotator("n-text");
    const range = api.relocateTextQuote(
      "document",
      "billed annually",
      "All prices in USD,",
      "with 14-day refund.",
    );
    expect(range).not.toBeNull();
    expect(range!.toString()).toBe("billed annually");
    expect((range!.commonAncestorContainer.parentElement as HTMLElement).className).toBe("p2");
  });

  it("enables user-select override & blocks author selectstart prevention ONLY in text mode", () => {
    document.body.innerHTML = `<div id="card" style="user-select:none">Locked copy</div>`;
    const { api } = loadAnnotator("n-lock");
    const authorBlocked = vi.fn((e: Event) => e.preventDefault());
    document.addEventListener("selectstart", authorBlocked);

    // Browse mode: tool attr absent, author selectstart listener still runs
    api.handleCommand({ type: "ah-html-set-tool", nonce: "n-lock", tool: "browse", readonly: false });
    expect(document.documentElement.hasAttribute("data-ah-tool")).toBe(false);
    const evBrowse = new Event("selectstart", { cancelable: true, bubbles: true });
    document.getElementById("card")!.dispatchEvent(evBrowse);
    expect(authorBlocked).toHaveBeenCalledTimes(1);
    expect(evBrowse.defaultPrevented).toBe(true);

    // Text mode: tool attr set and author selectstart blocking is stopped before reaching author listener
    api.handleCommand({ type: "ah-html-set-tool", nonce: "n-lock", tool: "text", readonly: false });
    expect(document.documentElement.getAttribute("data-ah-tool")).toBe("text");
    const evText = new Event("selectstart", { cancelable: true, bubbles: true });
    document.getElementById("card")!.dispatchEvent(evText);
    expect(authorBlocked).toHaveBeenCalledTimes(1);
    expect(evText.defaultPrevented).toBe(false);

    // Wrong nonce command is ignored
    api.handleCommand({ type: "ah-html-set-tool", nonce: "bad", tool: "browse", readonly: false });
    expect(document.documentElement.getAttribute("data-ah-tool")).toBe("text");

    document.removeEventListener("selectstart", authorBlocked);
  });

  it("picks non-interactive elements via single-finger touch tap on iOS and deduplicates trailing click", () => {
    document.body.innerHTML = `<section class="hero"><h3 id="title">Pricing</h3></section>`;
    const heading = document.getElementById("title")!;
    mockRect(heading, { left: 20, top: 40, width: 160, height: 32 });
    const origEfp = document.elementsFromPoint;
    Object.defineProperty(document, "elementsFromPoint", {
      configurable: true,
      value: () => [heading, document.body, document.documentElement],
    });

    try {
      const { api, posted } = loadAnnotator("n-ios-tap", true);
      api.handleCommand({ type: "ah-html-set-tool", nonce: "n-ios-tap", tool: "element", readonly: false });

      const ts = new Event("touchstart", { bubbles: true, cancelable: true }) as Event & {
        touches: Array<{ clientX: number; clientY: number }>;
      };
      Object.defineProperty(ts, "touches", { value: [{ clientX: 50, clientY: 50 }] });
      heading.dispatchEvent(ts);

      const te = new Event("touchend", { bubbles: true, cancelable: true }) as Event & {
        changedTouches: Array<{ clientX: number; clientY: number }>;
      };
      Object.defineProperty(te, "changedTouches", { value: [{ clientX: 52, clientY: 51 }] });
      heading.dispatchEvent(te);

      // Trailing synthetic click right after touchend must be deduplicated.
      heading.dispatchEvent(new MouseEvent("click", { bubbles: true, cancelable: true, clientX: 52, clientY: 51 }));

      const picks = posted.filter((m) => (m as { type?: string }).type === "ah-html-pick-element");
      expect(picks).toHaveLength(1);
      expect(picks[0]).toMatchObject({
        label: 'h3 "Pricing"',
        selector: "h3#title",
      });
    } finally {
      Object.defineProperty(document, "elementsFromPoint", { configurable: true, value: origEfp });
    }
  });
});
