// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import script from "./htmlFindScript.js?raw";
import iosScript from "../../ios/AskHuman/Resources/WebMarkdown/htmlFindScript.js?raw";

interface FindApi {
  handleCommand: (msg: unknown) => void;
  onKeydown: (event: unknown) => void;
  count: () => number;
  rangeAt: (index: number) => Range | null;
  setTheme: (theme: "light" | "dark") => void;
}
type Posted = Record<string, unknown>;

const NONCE = "nonce-1";
const factory = new Function(`${script}\nreturn initAskHumanHtmlFind;`)() as (cfg: unknown) => FindApi;

class FakeHighlight extends Set<Range> {
  priority = 0;
}

// jsdom has no layout, so tests that need boxes install their own; whatever it ships natively is put back.
const nativeGetClientRects = Object.getOwnPropertyDescriptor(Range.prototype, "getClientRects");

let registry: Map<string, FakeHighlight>;
let scrollBy: ReturnType<typeof vi.fn>;
let listeners: Array<{ target: EventTarget; type: string; fn: EventListenerOrEventListenerObject; capture: unknown }> = [];

// Every load() hooks window and document; unhook them so one test's runtime never answers another test's events.
function trackListeners() {
  for (const target of [window, document] as EventTarget[]) {
    const original = target.addEventListener.bind(target);
    vi.spyOn(target, "addEventListener").mockImplementation((type, fn, options) => {
      listeners.push({ target, type, fn: fn as EventListenerOrEventListenerObject, capture: options });
      original(type, fn as EventListener, options);
    });
  }
}

function unhookListeners() {
  for (const { target, type, fn, capture } of listeners) target.removeEventListener(type, fn, capture as boolean);
  listeners = [];
}

// A page of its own. A runtime leaves its highlight style in the head and its overlay host beside the body, and jsdom reads
// every style sheet of the document to compute the style of every element: each runtime left behind slows the next one.
function clearDocument() {
  document.head.innerHTML = "";
  document.body.innerHTML = "";
  // The overlay host sits outside <body>, so clearing the body leaves a previous test's behind.
  document.querySelectorAll("ah-find-root").forEach((host) => host.remove());
}

function load(options: { searchDetails?: boolean; overlayOnly?: boolean; theme?: "light" | "dark"; mac?: boolean; skip?: string; hostScrolls?: boolean } = {}) {
  const posted: Posted[] = [];
  const api = factory({
    nonce: NONCE,
    theme: options.theme ?? "light",
    mac: options.mac ?? true,
    overlayOnly: options.overlayOnly,
    skip: options.skip,
    hostScrolls: options.hostScrolls,
    searchDetails: options.searchDetails,
    post: (message: Posted) => posted.push(message),
  });
  return { api, posted };
}

let seq = 0;
function find(api: FindApi, posted: Posted[], query: string, extra: Record<string, unknown> = {}) {
  api.handleCommand({ type: "ah-html-find", seq: ++seq, query, caseSensitive: false, navigate: false, current: 0, ...extra });
  return lastResult(posted);
}
function go(api: FindApi, posted: Posted[], delta: number) {
  api.handleCommand({ type: "ah-html-find-go", seq: ++seq, delta });
  return lastResult(posted);
}
function lastResult(posted: Posted[]) {
  const results = posted.filter((m) => m.type === "ah-html-find-result");
  const last = results[results.length - 1];
  return last ? { seq: last.seq, total: last.total, current: last.current } : null;
}
const texts = (name: string) => [...(registry.get(name) ?? [])].map((range) => range.toString());

function rectOf(top: number, left = 300) {
  return { top, bottom: top + 20, left, right: left + 60, width: 60, height: 20 } as DOMRect;
}

beforeEach(() => {
  registry = new Map();
  // Every text node gets a box unless a test says otherwise.
  Range.prototype.getClientRects = (() => [rectOf(250)]) as unknown as Range["getClientRects"];
  scrollBy = vi.spyOn(window, "scrollBy").mockImplementation(() => {}) as unknown as ReturnType<typeof vi.fn>;
  vi.stubGlobal("CSS", { highlights: registry });
  vi.stubGlobal("Highlight", FakeHighlight);
  clearDocument();
  trackListeners();
});

afterEach(() => {
  unhookListeners();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
  vi.useRealTimers();
  if (nativeGetClientRects) Object.defineProperty(Range.prototype, "getClientRects", nativeGetClientRects);
  else delete (Range.prototype as { getClientRects?: unknown }).getClientRects;
  delete (document as { readyState?: unknown }).readyState;
  delete (document.documentElement as { scrollHeight?: unknown }).scrollHeight;
  delete (document.documentElement as { scrollWidth?: unknown }).scrollWidth;
  window.getSelection()?.removeAllRanges();
});

describe("htmlFindScript as shipped", () => {
  it("is the same file the phone app bundles", () => {
    expect(iosScript).toBe(script);
  });

  it("can sit inside an inline script element of a page", () => {
    expect(script).not.toMatch(/<\/script|<!--/i);
  });
});

describe("htmlFindScript matching", () => {
  it("finds text across inline elements and ignores letter case by default", () => {
    document.body.innerHTML = "<p>Foo <b>fo</b>o bar</p><p>FOO</p>";
    const { api, posted } = load();
    expect(find(api, posted, "foo")).toMatchObject({ total: 3, current: 0 });
    expect(texts("ah-find")).toEqual(["Foo", "foo", "FOO"]);
    expect(texts("ah-find-current")).toEqual(["Foo"]);
  });

  it("matches case exactly on request", () => {
    document.body.innerHTML = "<p>Foo foo FOO</p>";
    const { api, posted } = load();
    expect(find(api, posted, "Foo", { caseSensitive: true })).toMatchObject({ total: 1 });
    expect(texts("ah-find")).toEqual(["Foo"]);
  });

  it("reads whitespace the way it renders, mapping hits back to the source text", () => {
    document.body.innerHTML = "<p>a   b\n c</p><p>x\u00a0y</p>";
    const { api, posted } = load();
    expect(find(api, posted, "a b c")).toMatchObject({ total: 1 });
    expect(texts("ah-find")).toEqual(["a   b\n c"]);
    expect(find(api, posted, "a  b\tc")).toMatchObject({ total: 1 });
    expect(find(api, posted, "x y")).toMatchObject({ total: 1 });
  });

  it("reads runs of spaces and line breaks in preformatted text as single spaces", () => {
    document.body.innerHTML = "<pre>a   b\nc</pre>";
    const { api, posted } = load();
    expect(find(api, posted, "a b c")).toMatchObject({ total: 1 });
    expect(texts("ah-find")).toEqual(["a   b\nc"]);
    expect(find(api, posted, "a   b")).toMatchObject({ total: 1 });
  });

  // The text of a block read a character at a time, as the plainest reading would: what the engine has to come to without
  // keeping an entry for every character.
  function readByCharacter(block: Element) {
    let text = "";
    const where: Array<[Node, number]> = [];
    let space = true;
    const walker = document.createTreeWalker(block, NodeFilter.SHOW_TEXT);
    for (let node = walker.nextNode(); node; node = walker.nextNode()) {
      const value = node.nodeValue ?? "";
      for (let i = 0; i < value.length; i++) {
        let ch = value.charAt(i);
        const code = value.charCodeAt(i);
        if (code === 32 || code === 9 || code === 10 || code === 13 || code === 12) {
          if (space) continue;
          ch = " ";
          space = true;
        } else {
          space = false;
          if (code === 160) ch = " ";
        }
        text += ch;
        where.push([node, i]);
      }
    }
    return { text, where };
  }

  const foldByCharacter = (text: string) =>
    Array.from({ length: text.length }, (_, i) => {
      const lower = text.charAt(i).toLowerCase();
      return lower.length === 1 ? lower : text.charAt(i);
    }).join("");

  // A thousand queries, each reading computed styles from jsdom: a quarter of a second on a quiet machine, and CPU work all the
  // way through, so a machine busy with a build stretches it tenfold or more. The budget is the work's, not a single assertion's.
  it("finds the same hits, in the same places, as reading the text a character at a time", { timeout: 30_000 }, () => {
    let state = 20260101;
    const random = (n: number) => {
      // mulberry32: a fixed sequence, so a failure can be run again.
      state = (state + 0x6d2b79f5) | 0;
      let t = Math.imul(state ^ (state >>> 15), 1 | state);
      t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
      return Math.floor((((t ^ (t >>> 14)) >>> 0) / 4294967296) * n);
    };
    const tokens = ["a", "b", "ab", "A", "B", " ", "  ", "\n", "\t", "\u00a0", "\u00a0\u00a0", " \n\t ", "\u0130", "\u03a3", "\u03c3", "\u00c0", "\u00e0", "xy"];
    const needles = ["a", "b", "A", "ab", "a b", "b a", " ", "ab ", " ab", "\u0130", "\u03c3", "\u03a3", "\u00e0", "\u00c0 a", "a  b", "x"];
    const pick = <T,>(items: T[]) => items[random(items.length)];
    const fill = (parent: Element, depth: number) => {
      for (let i = 0, n = 1 + random(4); i < n; i++) {
        if (depth < 2 && random(3) === 0) {
          const inline = document.createElement(pick(["b", "i", "span"]));
          fill(inline, depth + 1);
          parent.appendChild(inline);
        } else {
          let value = "";
          for (let j = 0, m = 1 + random(4); j < m; j++) value += pick(tokens);
          parent.appendChild(document.createTextNode(value));
        }
      }
    };

    let hits = 0;
    for (let round = 0; round < 250; round++) {
      // Every round has a page of its own: left to pile up, the runtimes of the rounds before slow each query of the rounds after.
      clearDocument();
      unhookListeners();
      const block = document.createElement(random(2) ? "p" : "pre");
      fill(block, 0);
      document.body.appendChild(block);
      const { api, posted } = load();
      const { text, where } = readByCharacter(block);
      for (const caseSensitive of [false, true]) {
        for (const query of [pick(needles), pick(needles)]) {
          const needle = caseSensitive ? query : foldByCharacter(query);
          const haystack = caseSensitive ? text : foldByCharacter(text);
          const expected: Array<[Node, number, Node, number]> = [];
          for (let at = haystack.indexOf(needle); at >= 0; at = haystack.indexOf(needle, at + needle.length)) {
            expected.push([where[at][0], where[at][1], where[at + needle.length - 1][0], where[at + needle.length - 1][1] + 1]);
          }
          const label = `round ${round}, “${query}”${caseSensitive ? " exactly" : ""} in ${JSON.stringify(block.textContent)}`;
          const result = find(api, posted, query, { caseSensitive });
          expect(result?.total, label).toBe(expected.length);
          expected.forEach(([startNode, startOffset, endNode, endOffset], i) => {
            const range = api.rangeAt(i)!;
            expect([range.startContainer, range.startOffset, range.endContainer, range.endOffset], label).toEqual([
              startNode, startOffset, endNode, endOffset,
            ]);
          });
          hits += expected.length;
        }
      }
    }
    // The cases are meant to find things: a run of nothing found would pass for the wrong reason.
    expect(hits).toBeGreaterThan(500);
  });

  it("never matches across block boundaries or line breaks", () => {
    document.body.innerHTML = "<div>foo</div><div>bar</div><p>baz<br>qux</p>";
    const { api, posted } = load();
    expect(find(api, posted, "foobar")).toMatchObject({ total: 0 });
    expect(find(api, posted, "foo bar")).toMatchObject({ total: 0 });
    expect(find(api, posted, "bazqux")).toMatchObject({ total: 0 });
    expect(find(api, posted, "baz")).toMatchObject({ total: 1 });
  });

  it("searches text that is rendered and skips what is not", () => {
    document.body.innerHTML = [
      "<style>.needle { color: red }</style>",
      "<script>var needle = 1;</script>",
      '<div style="display: none">needle</div>',
      '<p style="visibility: hidden">needle</p>',
      "<textarea>needle</textarea>",
      "<template>needle</template>",
      "<p>a needle here</p>",
    ].join("");
    const { api, posted } = load();
    expect(find(api, posted, "needle")).toMatchObject({ total: 1 });
    expect(texts("ah-find")).toEqual(["needle"]);
  });

  it("opens nested Markdown disclosures for the selected result only", () => {
    document.body.innerHTML = "<details><summary>A</summary><details><summary>B</summary>needle</details></details><details><summary>C</summary>other</details>";
    const { api, posted } = load({ searchDetails: true });
    expect(find(api, posted, "needle")).toMatchObject({ total: 1 });
    expect(document.querySelector("details[open]")).toBeNull();
    find(api, posted, "needle", { navigate: true });
    expect(document.querySelectorAll("details[open]")).toHaveLength(2);
  });

  it("shows only the summary of a closed details, and the rest once it is open", () => {
    document.body.innerHTML = "<details><summary>Sum needle</summary><p>hidden needle</p>loose needle</details><details><p>bare needle</p></details>";
    const { api, posted } = load();
    expect(find(api, posted, "needle")).toMatchObject({ total: 1 });
    expect(texts("ah-find")).toEqual(["needle"]);
    document.querySelectorAll("details").forEach((d) => { d.open = true; });
    expect(find(api, posted, "needle")).toMatchObject({ total: 4 });
  });

  it("leaves out what form controls and media draw themselves, and cuts the text around them", () => {
    document.body.innerHTML = "<p>pre<select><option>needle</option></select>post <video>needle fallback</video> <canvas>needle</canvas> needle</p>";
    const { api, posted } = load();
    expect(find(api, posted, "needle")).toMatchObject({ total: 1 });
    expect(find(api, posted, "prepost")).toMatchObject({ total: 0 });
    expect(find(api, posted, "post")).toMatchObject({ total: 1 });
  });

  it("reads text on both sides of a hidden element as one", () => {
    document.body.innerHTML = '<p>foo<span style="display: none">hidden</span>bar<script>var x</script>baz</p>';
    const { api, posted } = load();
    expect(find(api, posted, "foobarbaz")).toMatchObject({ total: 1 });
    expect(find(api, posted, "hidden")).toMatchObject({ total: 0 });
  });

  it("keeps the space between two inline elements as a space", () => {
    document.body.innerHTML = "<p><b>left</b> <i>right</i></p>";
    const { api, posted } = load();
    expect(find(api, posted, "left right")).toMatchObject({ total: 1 });
  });

  it("walks a document nested deeper than the call stack allows", () => {
    // jsdom attaches and styles nested trees recursively, so the deep tree stays detached and is served as the body.
    vi.spyOn(window, "getComputedStyle").mockReturnValue({ display: "inline", visibility: "visible" } as CSSStyleDeclaration);
    let node: HTMLElement = document.createElement("span");
    node.textContent = "deep needle";
    for (let level = 0; level < 20000; level++) {
      const span = document.createElement("span");
      span.appendChild(node);
      node = span;
    }
    vi.spyOn(document, "body", "get").mockReturnValue(node as HTMLBodyElement);
    const { api, posted } = load();
    expect(find(api, posted, "needle")).toMatchObject({ total: 1 });
  });

  it("drops the previous hits when the query becomes empty", () => {
    document.body.innerHTML = "<p>one one</p>";
    const { api, posted } = load();
    expect(find(api, posted, "one")).toMatchObject({ total: 2 });
    expect(find(api, posted, "")).toEqual(expect.objectContaining({ total: 0, current: -1 }));
    expect(registry.size).toBe(0);
  });

  it("leaves out the subtrees an embedding page marks as its own furniture, and cuts the text around them", () => {
    document.body.innerHTML = [
      '<p>pre<span data-skip>needle</span>post needle</p>',
      '<div data-skip><p>needle <b>needle</b></p></div>',
      "<p>a needle here</p>",
    ].join("");
    const { api, posted } = load({ skip: "[data-skip]" });
    expect(find(api, posted, "needle")).toMatchObject({ total: 2 });
    expect(find(api, posted, "prepost")).toMatchObject({ total: 0 });
    // Without the option nothing is left out.
    const plain = load();
    expect(find(plain.api, plain.posted, "needle")).toMatchObject({ total: 5 });
  });

  it("ignores a skip selector that is not valid", () => {
    document.body.innerHTML = "<p>needle</p>";
    const { api, posted } = load({ skip: "[" });
    expect(find(api, posted, "needle")).toMatchObject({ total: 1 });
  });

  it("lets the embedding page read the hits in document order", () => {
    document.body.innerHTML = "<p>one</p><p>two one</p>";
    const { api, posted } = load();
    expect(api.count()).toBe(0);
    expect(api.rangeAt(0)).toBeNull();
    find(api, posted, "one");
    expect(api.count()).toBe(2);
    expect(api.rangeAt(0)?.toString()).toBe("one");
    expect(api.rangeAt(1)?.startContainer.parentElement?.textContent).toBe("two one");
    expect(api.rangeAt(2)).toBeNull();
    find(api, posted, "");
    expect(api.count()).toBe(0);
  });
});

describe("htmlFindScript navigation and painting", () => {
  it("steps through the hits, wrapping at both ends", () => {
    document.body.innerHTML = "<p>x x x</p>";
    const { api, posted } = load();
    expect(find(api, posted, "x")).toMatchObject({ total: 3, current: 0 });
    expect(go(api, posted, 1)).toMatchObject({ current: 1 });
    expect(go(api, posted, 1)).toMatchObject({ current: 2 });
    expect(go(api, posted, 1)).toMatchObject({ current: 0 });
    expect(go(api, posted, -1)).toMatchObject({ current: 2 });
  });

  it("restores a remembered hit, clamped into range", () => {
    document.body.innerHTML = "<p>x x x</p>";
    const { api, posted } = load();
    expect(find(api, posted, "x", { current: 2 })).toMatchObject({ total: 3, current: 2 });
    expect(find(api, posted, "x", { current: 99 })).toMatchObject({ total: 3, current: 2 });
  });

  it("shows every hit with none of them current when the remembered index is negative", () => {
    document.body.innerHTML = "<p>x x x</p>";
    const { api, posted } = load();
    expect(find(api, posted, "x", { current: -1 })).toMatchObject({ total: 3, current: -1 });
    expect(registry.get("ah-find")?.size).toBe(3);
    expect(registry.get("ah-find-current")?.size).toBe(0);
    // Stepping from "none" lands on the first hit going forward and the last going back, and stays put for no step.
    expect(go(api, posted, 0)).toMatchObject({ current: -1 });
    expect(go(api, posted, 1)).toMatchObject({ current: 0 });
    expect(find(api, posted, "x", { current: -1 })).toMatchObject({ current: -1 });
    expect(go(api, posted, -1)).toMatchObject({ current: 2 });
  });

  it("moves the current hit to an absolute index, or to none", () => {
    document.body.innerHTML = "<p>ab ab ab</p>";
    const { api, posted } = load();
    find(api, posted, "ab", { current: -1 });
    const select = (index: number, extra: Record<string, unknown> = {}) => {
      api.handleCommand({ type: "ah-html-find-select", seq: ++seq, index, navigate: false, ...extra });
      return lastResult(posted);
    };
    expect(select(2)).toMatchObject({ total: 3, current: 2 });
    expect(registry.get("ah-find-current")?.size).toBe(1);
    expect(registry.get("ah-find")?.size).toBe(3);
    expect(select(99)).toMatchObject({ current: 2 });
    expect(select(-1)).toMatchObject({ total: 3, current: -1 });
    expect(registry.get("ah-find-current")?.size).toBe(0);
    expect(registry.get("ah-find")?.size).toBe(3);
    expect(select(1)).toMatchObject({ current: 1 });
    expect(select(Number.NaN)).toMatchObject({ current: -1 });
  });

  it("answers a select with nothing found as an empty result", () => {
    document.body.innerHTML = "<p>nothing</p>";
    const { api, posted } = load();
    find(api, posted, "zzz");
    api.handleCommand({ type: "ah-html-find-select", seq: ++seq, index: 0, navigate: true });
    expect(lastResult(posted)).toMatchObject({ total: 0, current: -1 });
    expect(posted[posted.length - 1]).not.toHaveProperty("rect");
  });

  it("echoes the request's sequence number so the host can drop stale answers", () => {
    document.body.innerHTML = "<p>x</p>";
    const { api, posted } = load();
    api.handleCommand({ type: "ah-html-find", seq: 41, query: "x", caseSensitive: false, navigate: false, current: 0 });
    expect(lastResult(posted)).toMatchObject({ seq: 41 });
    api.handleCommand({ type: "ah-html-find-go", seq: 42, delta: 1 });
    expect(lastResult(posted)).toMatchObject({ seq: 42 });
  });

  it("paints every hit and the current one through the highlight registry, and removes them on clear", () => {
    document.body.innerHTML = "<p>ab ab ab</p>";
    const { api, posted } = load();
    find(api, posted, "ab");
    expect(registry.get("ah-find")?.size).toBe(3);
    expect(registry.get("ah-find-current")?.size).toBe(1);
    expect(registry.get("ah-find-current")?.priority).toBe(1);
    const first = [...registry.get("ah-find-current")!][0];
    const object = registry.get("ah-find-current");
    go(api, posted, 1);
    expect([...registry.get("ah-find-current")!][0]).not.toBe(first);
    // The same Highlight object carries the current hit from one to the next: WebKit leaves the old one painted when the
    // object in the registry is replaced.
    expect(registry.get("ah-find-current")).toBe(object);
    expect(registry.get("ah-find-current")?.size).toBe(1);
    expect(registry.get("ah-find")?.size).toBe(3);
    api.handleCommand({ type: "ah-html-find-clear" });
    expect(registry.size).toBe(0);
    expect(go(api, posted, 1)).toMatchObject({ total: 0, current: -1 });
  });

  it("colours hits for the theme without touching the document's own styles", () => {
    document.body.innerHTML = "<p>ab</p>";
    const dark = load({ theme: "dark" });
    find(dark.api, dark.posted, "ab");
    const style = document.head.querySelector("style[data-ah-find-style]");
    expect(style?.textContent).toContain("::highlight(ah-find)");
    expect(style?.textContent).toContain("rgba(255, 214, 10, 0.42)");
    expect(document.head.querySelectorAll("style[data-ah-find-style]")).toHaveLength(1);
    find(dark.api, dark.posted, "ab");
    expect(document.head.querySelectorAll("style[data-ah-find-style]")).toHaveLength(1);
  });

  it("redraws the hits in the colours of a new theme when the host changes it", () => {
    document.body.innerHTML = "<p>ab</p>";
    const { api, posted } = load({ theme: "light" });
    find(api, posted, "ab");
    const style = document.head.querySelector("style[data-ah-find-style]");
    expect(style?.textContent).toContain("rgba(255, 214, 10, 0.72)");
    api.setTheme("dark");
    expect(document.head.querySelector("style[data-ah-find-style]")).toBe(style);
    expect(style?.textContent).toContain("rgba(255, 214, 10, 0.42)");
    expect(style?.textContent).not.toContain("rgba(255, 214, 10, 0.72)");
    // A search that comes after is drawn the same way, and a theme set before any search is not an error.
    find(api, posted, "ab");
    expect(document.head.querySelector("style[data-ah-find-style]")?.textContent).toContain("rgba(255, 159, 10, 0.62)");
    const fresh = load();
    expect(() => fresh.api.setTheme("light")).not.toThrow();
  });

  // The overlay lives in a closed shadow root; keep hold of the roots the runtime creates.
  function captureShadows() {
    const shadows: ShadowRoot[] = [];
    const attach = Element.prototype.attachShadow;
    vi.spyOn(Element.prototype, "attachShadow").mockImplementation(function (this: Element, init) {
      const root = attach.call(this, init);
      shadows.push(root);
      return root;
    });
    return shadows;
  }

  it("draws the overlay only inside the scroll container that holds the hit", () => {
    document.body.innerHTML = '<div id="pane" style="overflow-y: auto"><p>ab</p></div>';
    document.getElementById("pane")!.getBoundingClientRect = () => ({ top: 0, bottom: 100, left: 0, right: 200 }) as DOMRect;
    const shadows = captureShadows();
    let rect = rectOf(60, 20);
    Range.prototype.getClientRects = (() => [rect]) as unknown as Range["getClientRects"];
    const { api, posted } = load({ overlayOnly: true });
    find(api, posted, "ab");
    expect((shadows[0].firstElementChild as HTMLElement).style.height).toBe("20px");

    // Straddling the container's edge: only the part inside is drawn.
    rect = rectOf(90, 20);
    go(api, posted, 0);
    expect((shadows[0].firstElementChild as HTMLElement).style.height).toBe("10px");

    // Scrolled out of the container: nothing is drawn over what lies around it.
    rect = rectOf(150, 20);
    go(api, posted, 0);
    expect(shadows[0].childElementCount).toBe(0);
  });

  it("falls back to an overlay on the current hit where highlights are unavailable", () => {
    document.body.innerHTML = "<p>ab ab</p>";
    const shadows = captureShadows();
    Range.prototype.getClientRects = (() => [rectOf(40, 25)]) as unknown as Range["getClientRects"];
    const { api, posted } = load({ overlayOnly: true });
    find(api, posted, "ab");
    expect(registry.size).toBe(0);
    const host = document.querySelector("ah-find-root");
    expect(host).not.toBeNull();
    expect(host?.getAttribute("style")).toContain("pointer-events: none");
    expect(shadows).toHaveLength(1);
    const box = shadows[0].firstElementChild as HTMLElement;
    expect(shadows[0].childElementCount).toBe(1);
    expect(box.style.left).toBe("25px");
    expect(box.style.top).toBe("40px");
    go(api, posted, 1);
    expect(shadows[0].childElementCount).toBe(1);
    api.handleCommand({ type: "ah-html-find-clear" });
    expect(document.querySelector("ah-find-root")).toBeNull();
  });
});

describe("htmlFindScript scrolling", () => {
  function viewport() {
    Object.defineProperty(window, "innerHeight", { configurable: true, value: 600 });
    Object.defineProperty(window, "innerWidth", { configurable: true, value: 800 });
    return scrollBy;
  }

  it("centres the hit in the viewport only when asked to navigate", () => {
    document.body.innerHTML = "<p>needle</p>";
    const scrollBy = viewport();
    Range.prototype.getClientRects = (() => [rectOf(2000)]) as unknown as Range["getClientRects"];
    const { api, posted } = load();
    find(api, posted, "needle", { navigate: false });
    expect(scrollBy).not.toHaveBeenCalled();
    find(api, posted, "needle", { navigate: true });
    expect(scrollBy).toHaveBeenCalledWith(0, 1710);
  });

  it("reports where the hit sits in the viewport once it was brought into view, and only then", () => {
    document.body.innerHTML = "<p>needle needle</p>";
    const scrollBy = viewport();
    let top = 2000;
    Range.prototype.getClientRects = (() => [rectOf(top, 12)]) as unknown as Range["getClientRects"];
    scrollBy.mockImplementation(() => { top = 250; });
    const { api, posted } = load();
    const lastPosted = () => posted[posted.length - 1];
    find(api, posted, "needle", { navigate: false });
    expect(lastPosted()).not.toHaveProperty("rect");

    find(api, posted, "needle", { navigate: true });
    expect(lastPosted()).toMatchObject({ rect: { top: 250, left: 12, width: 60, height: 20 } });

    api.handleCommand({ type: "ah-html-find-select", seq: ++seq, index: 1, navigate: false });
    expect(lastPosted()).not.toHaveProperty("rect");
    top = 2000;
    api.handleCommand({ type: "ah-html-find-select", seq: ++seq, index: 1, navigate: true });
    expect(lastPosted()).toMatchObject({ current: 1, rect: { top: 250 } });

    top = 2000;
    go(api, posted, 1);
    expect(lastPosted()).toMatchObject({ current: 0, rect: { top: 250 } });

    // Nothing is current, so there is nothing to place.
    api.handleCommand({ type: "ah-html-find-select", seq: ++seq, index: -1, navigate: true });
    expect(lastPosted()).toMatchObject({ current: -1 });
    expect(lastPosted()).not.toHaveProperty("rect");
  });

  it("leaves a hit that is comfortably in view where it is", () => {
    document.body.innerHTML = "<p>needle needle</p>";
    const scrollBy = viewport();
    Range.prototype.getClientRects = (() => [rectOf(250)]) as unknown as Range["getClientRects"];
    const { api, posted } = load();
    find(api, posted, "needle", { navigate: true });
    go(api, posted, 1);
    expect(scrollBy).not.toHaveBeenCalled();
  });

  it("never pushes the page past its top or its end", () => {
    document.body.innerHTML = "<p>needle</p>";
    const scrollBy = viewport();
    Object.defineProperty(document.documentElement, "scrollHeight", { configurable: true, value: 1000 });
    Object.defineProperty(document.documentElement, "scrollWidth", { configurable: true, value: 800 });
    // Near the top of a page that is at its top: centring would need a scroll to a negative offset.
    Range.prototype.getClientRects = (() => [rectOf(5)]) as unknown as Range["getClientRects"];
    const { api, posted } = load();
    find(api, posted, "needle", { navigate: true });
    expect(scrollBy).not.toHaveBeenCalled();
    // Near the end of the page: only as far as the end.
    Range.prototype.getClientRects = (() => [rectOf(900)]) as unknown as Range["getClientRects"];
    find(api, posted, "needle", { navigate: true });
    expect(scrollBy).toHaveBeenCalledWith(0, 400);
  });

  it("leaves the page itself to a host that scrolls it, and still moves the containers inside it", () => {
    document.body.innerHTML = '<div id="pane" style="overflow-y: auto; overflow-x: hidden"><p>needle</p></div>';
    const scrollBy = viewport();
    const pane = document.getElementById("pane")!;
    let scrollTop = 0;
    Object.defineProperty(pane, "scrollTop", { configurable: true, get: () => scrollTop, set: (v: number) => { scrollTop = v; } });
    Object.defineProperty(pane, "scrollHeight", { configurable: true, value: 1000 });
    Object.defineProperty(pane, "clientHeight", { configurable: true, value: 100 });
    pane.getBoundingClientRect = () => ({ top: 100, bottom: 200, left: 0, right: 700 }) as DOMRect;
    Range.prototype.getClientRects = (() => [rectOf(2000)]) as unknown as Range["getClientRects"];
    const { api, posted } = load({ hostScrolls: true });
    find(api, posted, "needle", { navigate: true });
    expect(scrollTop).not.toBe(0);
    expect(scrollBy).not.toHaveBeenCalled();
    // The answer carries the rect the host scrolls by.
    expect(posted[posted.length - 1]).toHaveProperty("rect");
  });

  it("scrolls the nested container that holds the hit before the page", () => {
    document.body.innerHTML = '<div id="pane" style="overflow-y: auto; overflow-x: hidden"><p>needle</p></div>';
    const scrollBy = viewport();
    const pane = document.getElementById("pane")!;
    let scrollTop = 0;
    Object.defineProperty(pane, "scrollTop", { configurable: true, get: () => scrollTop, set: (v: number) => { scrollTop = v; } });
    Object.defineProperty(pane, "scrollHeight", { configurable: true, value: 1000 });
    Object.defineProperty(pane, "clientHeight", { configurable: true, value: 100 });
    pane.getBoundingClientRect = () => ({ top: 100, bottom: 200, left: 0, right: 700 }) as DOMRect;
    Range.prototype.getClientRects = (() => [rectOf(500)]) as unknown as Range["getClientRects"];
    const { api, posted } = load();
    find(api, posted, "needle", { navigate: true });
    expect(scrollTop).toBe(360);
    expect(scrollBy).not.toHaveBeenCalled();
  });
});

describe("htmlFindScript reports", () => {
  it("answers only commands from the parent window that carry its nonce", () => {
    document.body.innerHTML = "<p>x</p>";
    const { posted } = load();
    const send = (data: unknown, source: unknown = window.parent) => {
      const event = new MessageEvent("message", { data });
      Object.defineProperty(event, "source", { value: source });
      window.dispatchEvent(event);
    };
    const command = { type: "ah-html-find", seq: 9, query: "x", caseSensitive: false, navigate: false, current: 0 };
    send({ ...command, nonce: "forged" });
    send({ ...command });
    send({ ...command, nonce: NONCE }, {});
    send("ah-html-find");
    expect(lastResult(posted)).toBeNull();
    send({ ...command, nonce: NONCE });
    expect(lastResult(posted)).toMatchObject({ seq: 9, total: 1 });
  });

  it("announces readiness once the document is parsed", () => {
    Object.defineProperty(document, "readyState", { configurable: true, get: () => "loading" });
    const { posted } = load();
    expect(posted).toEqual([]);
    document.dispatchEvent(new Event("DOMContentLoaded"));
    expect(posted).toEqual([{ type: "ah-html-find-ready", nonce: NONCE }]);
  });

  it("announces readiness at once when the document is already parsed", () => {
    const { posted } = load();
    expect(posted).toEqual([{ type: "ah-html-find-ready", nonce: NONCE }]);
  });

  it("hands over the selection a moment after it settles, tidied and bounded", () => {
    vi.useFakeTimers();
    document.body.innerHTML = "<p>  some   chosen\n text  </p>";
    const { posted } = load();
    posted.length = 0;
    const select = () => {
      const range = document.createRange();
      range.selectNodeContents(document.querySelector("p")!);
      const selection = window.getSelection()!;
      selection.removeAllRanges();
      selection.addRange(range);
      document.dispatchEvent(new Event("selectionchange"));
    };
    select();
    select();
    expect(posted).toEqual([]);
    vi.advanceTimersByTime(130);
    expect(posted).toEqual([{ type: "ah-html-find-selection", nonce: NONCE, text: "some chosen text" }]);
    select();
    vi.advanceTimersByTime(130);
    expect(posted).toHaveLength(1);
    document.body.innerHTML = `<p>${"w".repeat(500)}</p>`;
    select();
    vi.advanceTimersByTime(130);
    expect((posted[1].text as string).length).toBe(200);
  });

  describe("find shortcuts", () => {
    const keydown = (over: Record<string, unknown>) => ({
      isTrusted: true, isComposing: false, key: "f", metaKey: true, ctrlKey: false, shiftKey: false, altKey: false,
      preventDefault: vi.fn(), ...over,
    });

    it("hands ⌘F, ⌘G, ⇧⌘G and Escape to the host on macOS", () => {
      const { api, posted } = load({ mac: true });
      posted.length = 0;
      const open = keydown({ key: "F" });
      api.onKeydown(open);
      const next = keydown({ key: "g" });
      api.onKeydown(next);
      api.onKeydown(keydown({ key: "G", shiftKey: true }));
      const escape = keydown({ key: "Escape", metaKey: false });
      api.onKeydown(escape);
      expect(posted.map((m) => [m.type, m.key, m.metaKey, m.ctrlKey, m.shiftKey])).toEqual([
        ["ah-html-find-key", "f", true, false, false],
        ["ah-html-find-key", "g", true, false, false],
        ["ah-html-find-key", "g", true, false, true],
        ["ah-html-find-key", "Escape", false, false, false],
      ]);
      expect(posted.every((m) => m.nonce === NONCE)).toBe(true);
      expect(open.preventDefault).toHaveBeenCalled();
      expect(next.preventDefault).toHaveBeenCalled();
      // Escape belongs to the page too: the host only learns of it.
      expect(escape.preventDefault).not.toHaveBeenCalled();
    });

    it("hands Ctrl+F and Ctrl+G over elsewhere and leaves ⌘ chords to the page", () => {
      const { api, posted } = load({ mac: false });
      posted.length = 0;
      const open = keydown({ key: "f", metaKey: false, ctrlKey: true });
      api.onKeydown(open);
      api.onKeydown(keydown({ key: "g", metaKey: false, ctrlKey: true, shiftKey: true }));
      const meta = keydown({ key: "f" });
      api.onKeydown(meta);
      expect(posted.map((m) => [m.key, m.metaKey, m.ctrlKey, m.shiftKey])).toEqual([
        ["f", false, true, false],
        ["g", false, true, true],
      ]);
      expect(open.preventDefault).toHaveBeenCalled();
      expect(meta.preventDefault).not.toHaveBeenCalled();
    });

    it("leaves Ctrl+F to the page on macOS, where it is a text-editing binding", () => {
      const { api, posted } = load({ mac: true });
      posted.length = 0;
      const emacs = keydown({ key: "f", metaKey: false, ctrlKey: true });
      api.onKeydown(emacs);
      api.onKeydown(keydown({ key: "g", metaKey: true, ctrlKey: true }));
      expect(posted).toEqual([]);
      expect(emacs.preventDefault).not.toHaveBeenCalled();
    });

    it("delivers a selection still waiting out its delay ahead of the key that reads it", () => {
      vi.useFakeTimers();
      document.body.innerHTML = "<p>pick me</p>";
      const { api, posted } = load();
      posted.length = 0;
      const range = document.createRange();
      range.selectNodeContents(document.querySelector("p")!);
      window.getSelection()!.addRange(range);
      document.dispatchEvent(new Event("selectionchange"));
      api.onKeydown(keydown({ key: "f" }));
      expect(posted.map((m) => m.type)).toEqual(["ah-html-find-selection", "ah-html-find-key"]);
      expect(posted[0].text).toBe("pick me");
      // The flushed report is not sent a second time when its timer would have fired.
      vi.advanceTimersByTime(200);
      expect(posted).toHaveLength(2);
      // With no selection change pending, a key sends nothing extra.
      api.onKeydown(keydown({ key: "g" }));
      expect(posted.map((m) => m.type)).toEqual(["ah-html-find-selection", "ah-html-find-key", "ah-html-find-key"]);
    });

    it("ignores other keys, synthesized events, composition and Alt chords", () => {
      const { api, posted } = load();
      posted.length = 0;
      const other = keydown({ key: "a" });
      for (const event of [
        other,
        keydown({ key: "w" }),
        keydown({ key: "Enter", metaKey: false }),
        keydown({ isTrusted: false }),
        keydown({ isComposing: true }),
        keydown({ altKey: true }),
        keydown({ metaKey: false, ctrlKey: false }),
      ]) api.onKeydown(event);
      expect(posted).toEqual([]);
      expect(other.preventDefault).not.toHaveBeenCalled();
    });

    it("listens on the window in the capture phase so page handlers cannot swallow the keys", () => {
      load();
      const added = (window.addEventListener as unknown as { mock: { calls: unknown[][] } }).mock.calls;
      expect(added.some(([type, , capture]) => type === "keydown" && capture === true)).toBe(true);
    });
  });
});
