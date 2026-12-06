import { describe, expect, it } from "vitest";
import {
  applyFindMarks,
  clearFindMarks,
  findAllRanges,
  findHighlightableRanges,
  setAtomicFindText,
  setCurrentFindMark,
  scrollFindMarkIntoView,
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
});
