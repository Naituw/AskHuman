// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import engineScript from "./htmlFindScript.js?raw";
import pageScript from "../../ios/AskHuman/Resources/WebMarkdown/find.js?raw";

/**
 * The find of the phone's message page (`find.js`): the shared runtime searches the page's own text, and the HTML
 * preview cards, which are frames with a runtime of their own, join the same list of hits in reading order. jsdom has
 * no layout and no frames that run scripts, so the cards are stand-ins that answer the way a card's runtime does.
 */

interface PageFind {
  bootstrap: (nonce: string, theme: string) => string;
  cardCreated: (iframe: HTMLIFrameElement, nonce: string) => void;
  start: (query: string, caseSensitive: boolean, seq: number) => void;
  select: (index: number, navigate: boolean, seq: number) => void;
  stop: () => void;
  selection: () => string;
}
type Posted = Record<string, unknown>;

const globals = globalThis as unknown as Record<string, unknown>;
let posted: Posted[];
let queued: FrameRequestCallback[] = [];

class FakeHighlight extends Set<Range> {
  priority = 0;
}

function rectOf(top: number, left = 20): DOMRect {
  return { top, bottom: top + 20, left, right: left + 60, width: 60, height: 20 } as DOMRect;
}

function load(): PageFind {
  delete globals.AHFind;
  const factory = new Function(`${engineScript}\nreturn initAskHumanHtmlFind;`)();
  globals.initAskHumanHtmlFind = factory;
  new Function(pageScript)();
  return globals.AHFind as PageFind;
}

function lastResult() {
  const results = posted.filter((m) => m.type === "result");
  return results[results.length - 1];
}

/** A card the page knows: a frame whose runtime answers when the test says so. */
function addCard(parent: Element, nonce: string, options: { shown?: boolean } = {}) {
  const iframe = document.createElement("iframe");
  parent.appendChild(iframe);
  const sent: Posted[] = [];
  const window = iframe.contentWindow as Window;
  vi.spyOn(window, "postMessage").mockImplementation(((message: Posted) => {
    sent.push(message);
  }) as Window["postMessage"]);
  iframe.getClientRects = (() => (options.shown === false ? [] : [rectOf(100)])) as unknown as typeof iframe.getClientRects;
  iframe.getBoundingClientRect = (() => rectOf(300, 10)) as typeof iframe.getBoundingClientRect;
  const frame = {
    iframe,
    sent,
    say(data: Posted) {
      globalThis.window.dispatchEvent(new MessageEvent("message", { data: { nonce, ...data }, source: window }));
    },
  };
  return frame;
}

beforeEach(() => {
  posted = [];
  queued = [];
  document.head.innerHTML = "";
  document.body.innerHTML = '<div id="content"></div>';
  const registry = new Map<string, FakeHighlight>();
  vi.stubGlobal("CSS", { highlights: registry });
  vi.stubGlobal("Highlight", FakeHighlight);
  vi.stubGlobal("matchMedia", () => ({ matches: false }));
  Range.prototype.getClientRects = (() => [rectOf(250)]) as unknown as Range["getClientRects"];
  Object.defineProperty(window, "webkit", {
    configurable: true,
    value: { messageHandlers: { find: { postMessage: (message: Posted) => posted.push(message) } } },
  });
  vi.spyOn(window, "scrollBy").mockImplementation(() => {});
  vi.spyOn(window, "requestAnimationFrame").mockImplementation((callback: FrameRequestCallback) => {
    queued.push(callback);
    return queued.length;
  });
});

afterEach(() => {
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
  delete (window as unknown as { webkit?: unknown }).webkit;
  delete globals.initAskHumanHtmlFind;
  delete globals.AHFind;
  document.querySelectorAll("ah-find-root").forEach((host) => host.remove());
});

function content(html: string) {
  const root = document.getElementById("content") as HTMLElement;
  root.innerHTML = html;
  return root;
}

describe("find on the phone's page: its own text", () => {
  it("counts the hits and makes none current until told", () => {
    content("<p>one fish</p><p>two fish</p>");
    const find = load();
    find.start("fish", false, 1);
    expect(lastResult()).toMatchObject({ seq: 1, total: 2, current: -1 });
    expect(lastResult()).not.toHaveProperty("rect");
  });

  it("moves the current hit and says where it is once it was asked to bring it into view", () => {
    content("<p>one fish</p><p>two fish</p>");
    const find = load();
    find.start("fish", false, 1);
    find.select(1, true, 2);
    expect(lastResult()).toMatchObject({ seq: 2, total: 2, current: 1, rect: { top: 250, left: 20, width: 60, height: 20 } });
    find.select(0, false, 3);
    expect(lastResult()).toMatchObject({ seq: 3, current: 0 });
    expect(lastResult()).not.toHaveProperty("rect");
    find.select(-1, false, 4);
    expect(lastResult()).toMatchObject({ seq: 4, total: 2, current: -1 });
  });

  it("leaves scrolling the page to the app, whose scroll view it lies in", () => {
    content("<p>one fish</p>");
    Object.defineProperty(window, "innerHeight", { configurable: true, value: 600 });
    Object.defineProperty(window, "innerWidth", { configurable: true, value: 400 });
    Range.prototype.getClientRects = (() => [rectOf(2000)]) as unknown as Range["getClientRects"];
    const find = load();
    find.start("fish", false, 1);
    find.select(0, true, 2);
    // A page pushed with `scrollBy` would end up in the overscroll of its web view.
    expect(window.scrollBy).not.toHaveBeenCalled();
    expect(lastResult()).toMatchObject({ seq: 2, current: 0, rect: { top: 2000 } });
  });

  it("answers an empty query with no hits and clears them on stop", () => {
    content("<p>Fish</p>");
    const find = load();
    find.start("fish", false, 1);
    expect(lastResult()).toMatchObject({ total: 1 });
    find.start("", false, 2);
    expect(lastResult()).toMatchObject({ seq: 2, total: 0, current: -1 });
    find.start("fish", true, 3);
    expect(lastResult()).toMatchObject({ total: 0 });
    find.start("Fish", true, 4);
    expect(lastResult()).toMatchObject({ total: 1 });
    find.stop();
    find.select(0, true, 5);
    expect(lastResult()).toMatchObject({ seq: 5, total: 0, current: -1 });
  });

  it("matches letter case only when asked to", () => {
    content("<p>Fish fish</p>");
    const find = load();
    find.start("fish", true, 1);
    expect(lastResult()).toMatchObject({ total: 1 });
    find.start("fish", false, 2);
    expect(lastResult()).toMatchObject({ total: 2 });
  });

  it("leaves out the bars and notes the page draws around its blocks", () => {
    content(
      '<div class="code-block"><div class="blk-bar" data-find-skip><span>needle</span></div><pre>a needle</pre>' +
        '<div class="mermaid-status">needle</div></div><div class="html-preview-status">needle</div><p>needle</p>',
    );
    const find = load();
    find.start("needle", false, 1);
    expect(lastResult()).toMatchObject({ total: 2 });
  });

  it("answers selection with the words selected on the page, tidied", () => {
    content("<p>some   selected\nwords</p>");
    const find = load();
    const range = document.createRange();
    range.selectNodeContents(document.querySelector("p") as Node);
    window.getSelection()?.removeAllRanges();
    window.getSelection()?.addRange(range);
    expect(find.selection()).toBe("some selected words");
    window.getSelection()?.removeAllRanges();
    expect(find.selection()).toBe("");
  });

  it("hands the page's find shortcuts to the app", () => {
    content("<p>fish</p>");
    // A key typed by a person is trusted; the runtime listens on the window, so the listener is taken from there.
    const listeners: Array<(event: unknown) => void> = [];
    const add = window.addEventListener.bind(window);
    vi.spyOn(window, "addEventListener").mockImplementation(((type: string, listener: EventListener, options?: unknown) => {
      if (type === "keydown") listeners.push(listener as (event: unknown) => void);
      add(type, listener, options as boolean);
    }) as typeof window.addEventListener);
    const find = load();
    find.start("fish", false, 1);
    expect(listeners).toHaveLength(1);
    const typed = (key: string, extra: Record<string, unknown>) => ({
      isTrusted: true, isComposing: false, key, metaKey: false, ctrlKey: false, shiftKey: false, altKey: false,
      preventDefault: () => {}, ...extra,
    });
    listeners[0](typed("G", { metaKey: true, shiftKey: true }));
    listeners[0](typed("Escape", {}));
    listeners[0](typed("x", { metaKey: true }));
    expect(posted.filter((m) => m.type === "key")).toEqual([
      { type: "key", key: "g", metaKey: true, ctrlKey: false, shiftKey: true, altKey: false },
      { type: "key", key: "Escape", metaKey: false, ctrlKey: false, shiftKey: false, altKey: false },
    ]);
  });
});

describe("find on the phone's page: following the page", () => {
  it("finds the hits anew when the content is drawn again, keeping the current one in place", async () => {
    const root = content("<p>fish</p><p>fish</p>");
    const find = load();
    find.start("fish", false, 1);
    find.select(1, false, 2);
    expect(lastResult()).toMatchObject({ total: 2, current: 1 });

    root.innerHTML = "<p>fish</p><p>fish</p><p>fish</p>";
    await Promise.resolve();
    expect(queued).toHaveLength(1);
    queued.shift()?.(0);
    expect(lastResult()).toMatchObject({ total: 3, current: 1 });

    root.innerHTML = "<p>fish</p>";
    await Promise.resolve();
    queued.shift()?.(0);
    expect(lastResult()).toMatchObject({ total: 1, current: 0 });

    root.innerHTML = "<p>nothing</p>";
    await Promise.resolve();
    queued.shift()?.(0);
    expect(lastResult()).toMatchObject({ total: 0, current: -1 });
  });

  it("does not look at the page while there is no search", async () => {
    const root = content("<p>fish</p>");
    const find = load();
    find.start("fish", false, 1);
    find.stop();
    root.innerHTML = "<p>fish fish</p>";
    await Promise.resolve();
    expect(queued).toHaveLength(0);
  });

  it("coalesces a burst of changes into one new search", async () => {
    const root = content("<p>fish</p>");
    const find = load();
    find.start("fish", false, 1);
    root.appendChild(document.createElement("p")).textContent = "fish";
    root.appendChild(document.createElement("p")).textContent = "fish";
    await Promise.resolve();
    expect(queued).toHaveLength(1);
  });
});

describe("find on the phone's page: cards", () => {
  const body = "<p>needle a</p><div id=\"slot\"></div><p>needle b</p>";

  function setup() {
    const root = content(body);
    const find = load();
    const card = addCard(root.querySelector("#slot") as Element, "card-1");
    find.cardCreated(card.iframe, "card-1");
    return { find, card, root };
  }

  it("asks a card to search once it is ready, and not before", () => {
    const { find, card } = setup();
    find.start("needle", false, 1);
    expect(card.sent).toEqual([]);
    card.say({ type: "ah-html-find-ready" });
    expect(card.sent).toEqual([
      { type: "ah-html-find", seq: 1, query: "needle", caseSensitive: false, navigate: false, current: -1, nonce: "card-1" },
    ]);
  });

  it("puts the hits of a card where the card stands among the hits of the text", () => {
    const { find, card } = setup();
    card.say({ type: "ah-html-find-ready" });
    find.start("needle", false, 1);
    expect(lastResult()).toMatchObject({ total: 2 });
    card.say({ type: "ah-html-find-result", seq: 1, total: 3, current: -1 });
    expect(lastResult()).toMatchObject({ total: 5, current: -1 });

    // 0: "needle a"; 1-3: the card; 4: "needle b".
    find.select(0, false, 2);
    expect(lastResult()).toMatchObject({ current: 0 });
    expect(card.sent[card.sent.length - 1]).toMatchObject({ type: "ah-html-find-select", index: -1, navigate: false });

    find.select(2, true, 3);
    expect(card.sent[card.sent.length - 1]).toMatchObject({ type: "ah-html-find-select", seq: 3, index: 1, navigate: true });
    expect(lastResult()).toMatchObject({ seq: 3, total: 5, current: 2 });
    expect(lastResult()).not.toHaveProperty("rect");
    // The card says where its hit is in its own document; the page says where that is in the page.
    card.say({ type: "ah-html-find-result", seq: 3, total: 3, current: 1, rect: { top: 40, left: 5, width: 30, height: 18 } });
    expect(lastResult()).toMatchObject({ current: 2, rect: { top: 340, left: 15, width: 30, height: 18 } });

    find.select(4, true, 4);
    expect(lastResult()).toMatchObject({ seq: 4, current: 4, rect: { top: 250 } });
    expect(card.sent[card.sent.length - 1]).toMatchObject({ type: "ah-html-find-select", index: -1 });
  });

  it("keeps the current hit when a card that comes first finishes counting later", () => {
    const { find, card } = setup();
    find.start("needle", false, 1);
    find.select(1, false, 2);
    // Without the card the second hit is "needle b".
    expect(lastResult()).toMatchObject({ total: 2, current: 1 });
    card.say({ type: "ah-html-find-ready" });
    card.say({ type: "ah-html-find-result", seq: 1, total: 3, current: -1 });
    expect(lastResult()).toMatchObject({ total: 5, current: 4 });
  });

  it("leaves a card out while it shows its source and not its page, or once it is gone", () => {
    const { find, card } = setup();
    card.say({ type: "ah-html-find-ready" });
    find.start("needle", false, 1);
    card.say({ type: "ah-html-find-result", seq: 1, total: 3, current: -1 });
    expect(lastResult()).toMatchObject({ total: 5 });
    card.iframe.getClientRects = (() => []) as unknown as typeof card.iframe.getClientRects;
    find.start("needle", false, 2);
    expect(lastResult()).toMatchObject({ total: 2 });
    card.iframe.getClientRects = (() => [rectOf(100)]) as unknown as typeof card.iframe.getClientRects;
    find.start("needle", false, 3);
    card.say({ type: "ah-html-find-result", seq: 3, total: 3, current: -1 });
    expect(lastResult()).toMatchObject({ total: 5 });
    card.iframe.remove();
    find.start("needle", false, 4);
    expect(lastResult()).toMatchObject({ total: 2 });
  });

  it("ignores what does not come from a card with the right nonce", () => {
    const { find, card } = setup();
    card.say({ type: "ah-html-find-ready" });
    find.start("needle", false, 1);
    card.say({ type: "ah-html-find-result", seq: 1, total: 3, current: -1, nonce: "someone-else" });
    expect(lastResult()).toMatchObject({ total: 2 });
    window.dispatchEvent(new MessageEvent("message", { data: { type: "ah-html-find-result", nonce: "card-1", total: 9, current: -1 }, source: window }));
    expect(lastResult()).toMatchObject({ total: 2 });
  });

  it("clears the cards when the search stops, and sends their shortcuts to the app", () => {
    const { find, card } = setup();
    card.say({ type: "ah-html-find-ready" });
    find.start("needle", false, 1);
    card.say({ type: "ah-html-find-result", seq: 1, total: 3, current: -1 });
    card.say({ type: "ah-html-find-key", key: "Escape", metaKey: false, ctrlKey: false, shiftKey: false, altKey: false });
    expect(posted).toContainEqual({ type: "key", key: "Escape", metaKey: false, ctrlKey: false, shiftKey: false, altKey: false });
    find.stop();
    expect(card.sent[card.sent.length - 1]).toMatchObject({ type: "ah-html-find-clear" });
  });

  it("gives a card's document a runtime of its own that can be put in an inline script", () => {
    const find = load();
    const script = find.bootstrap("n-1", "dark");
    expect(script).toContain("function initAskHumanHtmlFind(");
    expect(script).toContain('nonce:"n-1"');
    expect(script).toContain('theme:"dark"');
    expect(script).not.toMatch(/<\/script|<!--/i);
    // It runs where there is no parent frame to talk to, without a fuss.
    document.body.innerHTML = "<p>fish</p>";
    expect(() => new Function(script)()).not.toThrow();
  });
});
