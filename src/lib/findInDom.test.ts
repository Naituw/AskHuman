import { describe, expect, it } from "vitest";
import {
  applyFindMarks,
  clearFindFrame,
  clearFindMarks,
  collectFindableText,
  findAllRanges,
  findHighlightableHits,
  findHighlightableRanges,
  setAtomicFindText,
  setCurrentFindMark,
  setFindFrame,
  scrollFindMarkIntoView,
  scrollFindRectIntoView,
  type FindFrame,
} from "./findInDom";

describe("scrollFindMarkIntoView", () => {
  function place(element: Element, left: number, top: number, width: number, height: number) {
    element.getBoundingClientRect = () => new DOMRect(left, top, width, height);
  }

  it.each(["message", "panel"])("reveals table hits past the sticky column in the %s", pane => {
    const viewport = document.createElement("div");
    viewport.innerHTML = '<div class="table-block has-sticky-col"><div><table><thead><tr><th>A</th><th>B</th></tr></thead>' +
      '<tbody><tr><td><mark>a</mark></td><td><mark>b</mark></td></tr></tbody></table></div></div>';
    const block = viewport.firstElementChild!;
    const scroller = pane === "message" ? block.firstElementChild! : viewport;
    if (pane === "message") scroller.classList.add("table-scroll");
    else block.classList.add("inline-block-table");
    const [first, second] = viewport.querySelectorAll("mark");
    place(viewport, 10, 100, 300, 300);
    place(scroller, 10, 100, 300, 300);
    place(first.parentElement!, 10, 100, 80, 30);
    place(viewport.querySelector("thead")!, 10, 100, 380, 70);
    place(second, 35, 155, 20, 10);
    scroller.scrollLeft = 140; viewport.scrollTop = 300;
    scrollFindMarkIntoView(second, viewport, 16);
    expect(scroller.scrollLeft).toBe(73);
    expect(viewport.scrollTop).toBe(pane === "panel" ? 175 : 300);
    place(first, 12, 210, 20, 10);
    scrollFindMarkIntoView(first, viewport, 16);
    expect(scroller.scrollLeft).toBe(73);
  });

  it.each(["nested", "expanded"])("scrolls the %s code viewport horizontally even when a hit is vertically visible", kind => {
    const viewport = document.createElement("div");
    viewport.innerHTML = "<pre><code><mark>hit</mark></code></pre>";
    const pre = viewport.querySelector("pre")!;
    if (kind === "expanded") pre.classList.add("attachment-preview-text");
    for (const element of [viewport, pre]) place(element, 20, 100, 300, 300);
    const mark = viewport.querySelector("mark")!;
    place(mark, 540, 250, 20, 10);
    scrollFindMarkIntoView(mark, viewport, 48);
    expect(viewport.scrollTop).toBe(0);
    expect((kind === "expanded" ? viewport : pre).scrollLeft).toBe(508);
    expect((kind === "expanded" ? pre : viewport).scrollLeft).toBe(0);
  });
});

describe("scrollFindRectIntoView", () => {
  function pane(top: number, height: number, scrollTop: number) {
    const viewport = document.createElement("div");
    viewport.getBoundingClientRect = () => new DOMRect(0, top, 400, height);
    viewport.scrollTop = scrollTop;
    return viewport;
  }

  it("centres a hit that lies outside the reading pane", () => {
    const viewport = pane(100, 400, 50);
    scrollFindRectIntoView({ top: 700, bottom: 720 }, viewport, 48);
    expect(viewport.scrollTop).toBe(50 + (700 - 100) - (400 - 20) / 2);
  });

  it("centres a hit that is too close to an edge, and leaves a comfortable one alone", () => {
    const near = pane(100, 400, 50);
    scrollFindRectIntoView({ top: 110, bottom: 130 }, near, 48);
    expect(near.scrollTop).toBe(50 + 10 - 190);

    const inside = pane(100, 400, 50);
    scrollFindRectIntoView({ top: 250, bottom: 270 }, inside, 48);
    expect(inside.scrollTop).toBe(50);
  });
});

function fakeFrame(searchable = true): FindFrame {
  return {
    searchable: () => searchable,
    find: async () => null,
    select: async () => null,
    findClear: () => {},
    bounds: () => null,
  };
}

describe("embedded documents among the text", () => {
  it("reports each searchable one at the offset it stands at, in reading order", () => {
    const root = document.createElement("div");
    root.innerHTML = "<p>needle one</p><div class=\"card\"><iframe></iframe></div><p>two needle</p><iframe class=\"late\"></iframe>";
    const card = root.querySelector<HTMLElement>(".card iframe")!;
    const late = root.querySelector<HTMLElement>(".late")!;
    const first = fakeFrame();
    const second = fakeFrame();
    setFindFrame(card, first);
    setFindFrame(late, second);

    const hits = findHighlightableHits(root, "needle", false);
    expect(hits.ranges).toEqual([{ start: 0, end: 6 }, { start: 14, end: 20 }]);
    expect(hits.frames.map((slot) => [slot.frame, slot.element, slot.offset])).toEqual([
      [first, card, "needle one".length],
      [second, late, "needle one".length + "two needle".length],
    ]);
    // The plain text, marks and the old range helper never see the documents.
    expect(findHighlightableRanges(root, "needle", false)).toEqual(hits.ranges);
    expect(collectFindableText(root)).toBe("needle onetwo needle");
    expect(applyFindMarks(root, "needle", false)).toHaveLength(2);
    expect(root.querySelectorAll("iframe")).toHaveLength(2);
  });

  it("leaves out one that cannot be searched yet, and one that was unregistered", () => {
    const root = document.createElement("div");
    root.innerHTML = "<iframe class=\"a\"></iframe><iframe class=\"b\"></iframe><iframe class=\"c\"></iframe>";
    const [a, b, c] = Array.from(root.querySelectorAll("iframe"));
    setFindFrame(a, fakeFrame(false));
    setFindFrame(b, fakeFrame(true));
    setFindFrame(c, fakeFrame(true));
    clearFindFrame(c);
    expect(findHighlightableHits(root, "x", false).frames.map((slot) => slot.element)).toEqual([b]);
  });

  it("does not look inside a container that asks to be skipped", () => {
    const root = document.createElement("div");
    root.innerHTML = "<div data-find-skip><iframe></iframe></div>";
    setFindFrame(root.querySelector("iframe")!, fakeFrame());
    expect(findHighlightableHits(root, "x", false).frames).toEqual([]);
  });
});

describe("findAllRanges", () => {
  it("finds case-insensitive non-overlapping ranges", () => {
    expect(findAllRanges("Foo foo FOO", "foo", false)).toEqual([
      { start: 0, end: 3 },
      { start: 4, end: 7 },
      { start: 8, end: 11 },
    ]);
  });

  it("respects case sensitivity", () => {
    expect(findAllRanges("Foo foo", "Foo", true)).toEqual([
      { start: 0, end: 3 },
    ]);
  });

  it("returns empty for empty query", () => {
    expect(findAllRanges("abc", "", false)).toEqual([]);
  });

  it("handles overlapping-style consecutive matches by advancing past needle", () => {
    expect(findAllRanges("aaaa", "aa", false)).toEqual([
      { start: 0, end: 2 },
      { start: 2, end: 4 },
    ]);
  });
});

describe("applyFindMarks / clearFindMarks", () => {
  it("wraps matches and clears them", () => {
    const root = document.createElement("div");
    root.textContent = "hello world hello";
    const marks = applyFindMarks(root, "hello", false);
    expect(marks).toHaveLength(2);
    expect(root.querySelectorAll("mark").length).toBe(2);
    expect(root.textContent).toBe("hello world hello");

    setCurrentFindMark(marks, 1);
    expect(marks[1]!.classList.contains("popup-find-hit-current")).toBe(true);
    expect(marks[0]!.classList.contains("popup-find-hit-current")).toBe(false);

    clearFindMarks(root);
    expect(root.querySelectorAll("mark").length).toBe(0);
    expect(root.textContent).toBe("hello world hello");
  });

  it("normalizes each parent at most once when clearing many marks", () => {
    const root = document.createElement("div");
    const p = document.createElement("p");
    p.textContent = "a a a a a a";
    root.appendChild(p);
    const marks = applyFindMarks(root, "a", false);
    expect(marks).toHaveLength(6);

    let normalizeCalls = 0;
    const orig = p.normalize.bind(p);
    p.normalize = () => {
      normalizeCalls += 1;
      orig();
    };
    clearFindMarks(root);
    expect(normalizeCalls).toBe(1);
    expect(p.textContent).toBe("a a a a a a");
  });

  it("skips textarea content", () => {
    const root = document.createElement("div");
    root.innerHTML = `<p>visible needle</p><textarea>needle</textarea>`;
    const marks = applyFindMarks(root, "needle", false);
    expect(marks).toHaveLength(1);
    expect(root.querySelector("textarea")!.value).toBe("needle");
  });

  it("treats a rendered diagram as one atomic match without touching its SVG", () => {
    const root = document.createElement("div");
    root.innerHTML =
      '<p>needle</p><div data-find-atomic><iframe></iframe><svg><text>keep</text></svg></div>';
    const diagram = root.querySelector<HTMLElement>("[data-find-atomic]")!;
    setAtomicFindText(diagram, "needle needle");
    const before = diagram.querySelector("svg")!.outerHTML;

    expect(findHighlightableRanges(root, "needle", false)).toHaveLength(2);
    const marks = applyFindMarks(root, "needle", false);
    expect(marks).toHaveLength(2);
    expect(diagram.querySelectorAll("[data-popup-find]")).toHaveLength(1);
    expect(diagram.querySelector("svg")!.outerHTML).toBe(before);

    setCurrentFindMark(marks, 1);
    expect(diagram.classList.contains("popup-find-atomic-current")).toBe(true);
    clearFindMarks(root);
    expect(diagram.querySelector("svg")!.outerHTML).toBe(before);
    expect(diagram.classList.contains("popup-find-atomic-hit")).toBe(false);
  });

  it("matches queries spanning syntax-highlighted token spans inside code blocks as one hit", () => {
    const root = document.createElement("div");
    root.innerHTML =
      '<pre><code><span class="ah-hl">const</span> <span class="ah-hl">x</span> <span class="ah-hl">=</span> <span class="ah-hl">42</span>; ' +
      '<span class="ah-hl">console</span>.<span class="ah-hl">log</span>(x); ' +
      '<span class="ah-hl">const</span> <span class="ah-hl">x</span>;</code></pre>';

    for (const [query, expected] of [
      ["const x", 2],
      ["x = 42", 1],
      ["console.log", 1],
      ["42;", 1],
      ["const", 2],
    ] as const) {
      expect(findHighlightableRanges(root, query, false), query).toHaveLength(expected);
      const marks = applyFindMarks(root, query, false);
      expect(marks, `${query} lead marks`).toHaveLength(expected);
      expect(root.querySelectorAll("[data-popup-find]"), `${query} data-popup-find`).toHaveLength(expected);
      clearFindMarks(root);
      expect(root.querySelectorAll("mark")).toHaveLength(0);
    }

    // Setting current hit lights up every fragment of a multi-token match and clears cleanly.
    const marks = applyFindMarks(root, "const x", false);
    expect(marks).toHaveLength(2);
    setCurrentFindMark(marks, 1);
    const active = Array.from(root.querySelectorAll("mark.popup-find-hit-current"));
    expect(active.map((el) => el.textContent).join("")).toBe("const x");
    expect(active.length).toBeGreaterThan(1);
    expect(marks[0]!.classList.contains("popup-find-hit-current")).toBe(false);

    clearFindMarks(root);
    expect(root.querySelectorAll("mark")).toHaveLength(0);
    expect(root.textContent).toBe("const x = 42; console.log(x); const x;");
  });

  it("does not match across separate paragraph elements or explicit <br> breaks inside code", () => {
    const root = document.createElement("div");
    root.innerHTML = "<p>needle one</p><p>two needle</p><code>foo<br>bar</code>";
    expect(findHighlightableRanges(root, "onetwo", false)).toHaveLength(0);
    expect(applyFindMarks(root, "onetwo", false)).toHaveLength(0);
    expect(findHighlightableRanges(root, "foobar", false)).toHaveLength(0);
    expect(applyFindMarks(root, "foobar", false)).toHaveLength(0);
  });

  it("preserves exact UTF-16 offsets after dotted capital I in case-insensitive multi-token Find", () => {
    const root = document.createElement("div");
    root.innerHTML =
      '<pre><code><span class="ah-hl">const</span> <mark class="an-mark">\u0130</mark> = 1; ' +
      '<span class="ah-hl">console</span>.<span class="ah-hl">log</span>(x);</code></pre>';
    const ranges = findHighlightableRanges(root, "console.log", false);
    expect(ranges).toHaveLength(1);
    expect(ranges[0]).toEqual({ start: 13, end: 24 });
    const marks = applyFindMarks(root, "console.log", false);
    expect(marks).toHaveLength(1);
    setCurrentFindMark(marks, 0);
    const active = Array.from(root.querySelectorAll("mark.popup-find-hit-current"));
    expect(active.map((el) => el.textContent).join("")).toBe("console.log");
    clearFindMarks(root);
    expect(root.textContent).toBe("const \u0130 = 1; console.log(x);");
  });
});
