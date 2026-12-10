// In-page find over a message that holds embedded HTML previews: each preview searches itself and answers later, and
// its hits are merged into the session in reading order without ever making the text results wait for it.
import { nextTick, ref } from "vue";
import { enableAutoUnmount, mount } from "@vue/test-utils";
import { afterEach, describe, expect, it, vi } from "vitest";
import { i18n } from "../../i18n";
import { clearFindFrame, setFindFrame, type FindFrame } from "../../lib/findInDom";
import type { HtmlFindResult } from "../../lib/htmlFind";
import { isMac } from "../../lib/platform";
import FindBar from "./FindBar.vue";
import { usePopupFind } from "./usePopupFind";

// jsdom has no CSS.escape; segment ids here are plain identifiers, so a minimal escape suffices.
if (typeof globalThis.CSS === "undefined") {
  (globalThis as unknown as { CSS: { escape: (s: string) => string } }).CSS = {
    escape: (s: string) => s.replace(/[^a-zA-Z0-9_-]/g, (c) => `\\${c}`),
  };
}

interface FakeFrameOptions {
  /** How many hits the document has for a search. */
  total?: (query: string, caseSensitive: boolean) => number;
  searchable?: () => boolean;
  /** Answers wait until the test settles them, so the order of events can be chosen. */
  manual?: boolean;
  /** Answers are never overtaken: an earlier request still gets its answer after a later one or after a clear. */
  late?: boolean;
  /** Where the document is on screen, and where the current hit sits inside it. */
  box?: { top: number; height: number };
  rect?: { top: number; height: number };
}

function fakeFrame(name: string, log: string[], options: FakeFrameOptions = {}) {
  const totalOf = options.total ?? (() => 0);
  let waiting: Array<{ result: HtmlFindResult; settle: (result: HtmlFindResult | null) => void }> = [];
  let total = 0;
  let current = -1;
  // Like the real client: a request supersedes the one before it, which resolves null.
  const overtake = () => {
    if (options.late) return;
    for (const earlier of waiting) earlier.settle(null);
    waiting = [];
  };
  const answer = (result: HtmlFindResult): Promise<HtmlFindResult | null> => {
    overtake();
    if (!options.manual) return Promise.resolve(result);
    return new Promise((settle) => waiting.push({ result, settle }));
  };
  const frame: FindFrame = {
    searchable: () => options.searchable?.() ?? true,
    find(query, caseSensitive, navigate, wanted) {
      log.push(`${name}:find(${query},${caseSensitive},${navigate},${wanted})`);
      total = totalOf(query, caseSensitive);
      current = total === 0 || wanted < 0 ? -1 : Math.min(wanted, total - 1);
      return answer({ total, current });
    },
    select(index, navigate) {
      log.push(`${name}:select(${index},${navigate})`);
      current = total === 0 || index < 0 ? -1 : Math.min(index, total - 1);
      const result: HtmlFindResult = { total, current };
      if (navigate && current >= 0 && options.rect) result.rect = { top: options.rect.top, left: 0, width: 30, height: options.rect.height };
      return answer(result);
    },
    findClear() {
      log.push(`${name}:clear`);
      overtake();
      total = 0;
      current = -1;
    },
    bounds: () => new DOMRect(0, options.box?.top ?? 0, 400, options.box?.height ?? 200),
  };
  return {
    frame,
    /** Settles the oldest answer still waiting. */
    settle(result?: HtmlFindResult | null) {
      const next = waiting.shift()!;
      next.settle(result === undefined ? next.result : result);
    },
    pending: () => waiting.length,
    current: () => current,
  };
}

/** The message's DOM: the text parts and one frame element between them, laid out as the page lays them out. */
function mountMessage(parts: Array<string | FindFrame>): { content: HTMLElement; segment: HTMLElement; frames: HTMLElement[] } {
  const content = document.createElement("div");
  content.getBoundingClientRect = () => ({ top: 0, bottom: 600, height: 600 }) as DOMRect;
  const segment = document.createElement("div");
  segment.setAttribute("data-find-seg", "message");
  const frames: HTMLElement[] = [];
  for (const part of parts) {
    if (typeof part === "string") {
      segment.append(document.createTextNode(part));
    } else {
      const slot = document.createElement("div");
      slot.className = "html-preview-canvas";
      setFindFrame(slot, part);
      frames.push(slot);
      segment.append(slot);
    }
  }
  content.append(segment);
  document.body.append(content);
  return { content, segment, frames };
}

function scrollSpy(content: HTMLElement): { top: () => number } {
  let value = 0;
  Object.defineProperty(content, "scrollTop", {
    configurable: true,
    get: () => value,
    set: (next: number) => { value = next; },
  });
  return { top: () => value };
}

function sessionOver(content: HTMLElement, messageText: string) {
  return usePopupFind({
    contentRef: ref(content),
    isConfirm: ref(false),
    confirmRequest: ref(null),
    messageText: ref(messageText),
    viewSource: ref(false),
    attachments: ref([]),
    questions: ref([]),
    liveTodoOptions: ref(false),
    todoPrefix: ref(""),
    confirmChoiceTexts: ref([]),
    confirmTitle: ref(""),
    confirmSummary: ref(""),
    confirmToolName: ref(""),
    confirmBodyText: ref(""),
    currentQ: ref(0),
    verticalMode: ref(true),
    revealQuestion: vi.fn(async () => {}),
  });
}

/** Lets every pending promise and render settle. */
async function settle(): Promise<void> {
  await new Promise((resolve) => setTimeout(resolve, 0));
  await nextTick();
}

const key = (name: "f" | "g" | "Escape", extra: Partial<{ shiftKey: boolean; altKey: boolean; primary: boolean }> = {}) => ({
  key: name,
  shiftKey: extra.shiftKey ?? false,
  altKey: extra.altKey ?? false,
  metaKey: isMac && (extra.primary ?? name !== "Escape"),
  ctrlKey: !isMac && (extra.primary ?? name !== "Escape"),
});

enableAutoUnmount(afterEach);
afterEach(() => {
  document.body.innerHTML = "";
});

describe("find over embedded HTML previews", () => {
  const TEXT = "alpha one  alpha two";

  it("merges a document's hits into the text hits in reading order", async () => {
    const log: string[] = [];
    const doc = fakeFrame("doc", log, { total: () => 3 });
    const { content } = mountMessage(["alpha one ", doc.frame, " alpha two"]);
    const find = sessionOver(content, TEXT);

    find.openFind(false);
    find.onFindQueryInput("alpha");
    await settle();

    expect(find.findTotal.value).toBe(5);
    expect(find.findCountLabel.value).toBe("1/5");
    // Counting asks for every hit painted and none of them current, and moves nothing in the document.
    expect(log).toEqual(["doc:find(alpha,false,false,-1)"]);

    await find.goFind(1);
    await settle();
    expect(find.findCurrent.value).toBe(1);
    expect(log.slice(1)).toEqual(["doc:select(0,true)"]);

    await find.goFind(2);
    await settle();
    expect(find.findCurrent.value).toBe(3);
    expect(doc.current()).toBe(2);
    expect(log.slice(2)).toEqual(["doc:select(2,true)"]);

    // The text hit after the document gets the highlight and the document gives its hit up.
    await find.goFind(1);
    await settle();
    expect(find.findCurrent.value).toBe(4);
    expect(doc.current()).toBe(-1);
    expect(content.querySelector(".popup-find-hit-current")?.textContent).toBe("alpha");
    expect(log.slice(3)).toEqual(["doc:select(-1,false)"]);
  });

  it("keeps the hit it landed on when a document standing before it answers late, and only renumbers it", async () => {
    const log: string[] = [];
    const doc = fakeFrame("doc", log, { total: () => 2, manual: true });
    const { content } = mountMessage([doc.frame, "alpha one"]);
    const find = sessionOver(content, "alpha one");

    find.openFind(false);
    find.onFindQueryInput("alpha");
    await settle();
    // The text is there at once and does not wait for the document.
    expect(find.findTotal.value).toBe(1);
    expect(find.findStatus.value).toBe("ready");
    expect(content.querySelector(".popup-find-hit-current")?.textContent).toBe("alpha");

    doc.settle();
    await settle();
    // The document's two hits come first in reading order, so the hit in front of the reader is now the third. The
    // view is not taken away from it, and the document is asked for nothing but its count.
    expect(find.findTotal.value).toBe(3);
    expect(find.findCurrent.value).toBe(2);
    expect(find.findCountLabel.value).toBe("3/3");
    expect(content.querySelector(".popup-find-hit-current")?.textContent).toBe("alpha");
    expect(log).toEqual(["doc:find(alpha,false,false,-1)"]);
  });

  it("lands on the first hit that turns up when the text has none, and stays there as the others answer", async () => {
    const log: string[] = [];
    const lower = fakeFrame("lower", log, { total: () => 3, manual: true });
    const upper = fakeFrame("upper", log, { total: () => 2, manual: true });
    const { content } = mountMessage([upper.frame, " in between ", lower.frame]);
    const find = sessionOver(content, " in between ");

    find.openFind(false);
    find.onFindQueryInput("alpha");
    await settle();
    expect(find.findTotal.value).toBe(0);
    expect(find.findCountLabel.value).toBe("");
    expect(find.findNoMatch.value).toBe(false);

    // The document lower down answers first: that is where the search lands.
    lower.settle();
    await settle();
    expect(find.findTotal.value).toBe(3);
    expect(find.findCurrent.value).toBe(0);
    expect(log.slice(2)).toEqual(["lower:select(0,true)"]);

    // The one above it joins in while the landing is still on its way: the hit in front of the reader is only
    // renumbered, and neither document is asked again (a second request would overtake the landing's scroll).
    upper.settle();
    await settle();
    expect(find.findTotal.value).toBe(5);
    expect(find.findCurrent.value).toBe(2);
    expect(find.findCountLabel.value).toBe("3/5");
    expect(log.slice(2)).toEqual(["lower:select(0,true)"]);
  });

  it("keeps the hit the reader moved to when a document answers late", async () => {
    const log: string[] = [];
    const doc = fakeFrame("doc", log, { total: () => 4, manual: true });
    const { content } = mountMessage([doc.frame, "alpha one alpha two"]);
    const find = sessionOver(content, "alpha one alpha two");

    find.openFind(false);
    find.onFindQueryInput("alpha");
    await settle();
    expect(find.findTotal.value).toBe(2);
    await find.goFind(1);
    await settle();
    expect(find.findCurrent.value).toBe(1);

    doc.settle();
    await settle();
    // The second text hit is still the one in front of the reader, now after the document's four.
    expect(find.findTotal.value).toBe(6);
    expect(find.findCurrent.value).toBe(5);
    expect(content.querySelectorAll(".popup-find-hit-current")).toHaveLength(1);
    expect(log).toEqual(["doc:find(alpha,false,false,-1)"]);
  });

  it("does not make the text results wait for a document that never answers", async () => {
    const log: string[] = [];
    const doc = fakeFrame("doc", log, { total: () => 9, manual: true });
    const { content } = mountMessage(["alpha one ", doc.frame, " alpha two"]);
    const find = sessionOver(content, TEXT);

    find.openFind(false);
    find.onFindQueryInput("alpha");
    await settle();
    expect(find.findTotal.value).toBe(2);
    expect(find.findStatus.value).toBe("ready");
    await find.goFind(1);
    await settle();
    expect(find.findCurrent.value).toBe(1);
    expect(content.querySelector(".popup-find-hit-current")?.textContent).toBe("alpha");
    // Nothing is said to a document whose count has not come back.
    expect(log).toEqual(["doc:find(alpha,false,false,-1)"]);
  });

  it("says neither a count nor no match while the only possible hits are in a document that is counting", async () => {
    const log: string[] = [];
    const doc = fakeFrame("doc", log, { total: (query) => (query === "chart" ? 2 : 0), manual: true });
    const { content } = mountMessage(["no text hits here ", doc.frame]);
    const find = sessionOver(content, "no text hits here ");

    find.openFind(false);
    find.onFindQueryInput("chart");
    await settle();
    // The bar never adds a status of its own for the wait: the status stays what it always is.
    expect(find.findStatus.value).toBe("ready");
    expect(find.findNoMatch.value).toBe(false);
    expect(find.findCountLabel.value).toBe("");

    doc.settle();
    await settle();
    expect(find.findTotal.value).toBe(2);
    expect(find.findCountLabel.value).toBe("1/2");

    // A document that has nothing is an honest "no match", once it has said so.
    find.onFindQueryInput("missing");
    await settle();
    expect(find.findStatus.value).toBe("ready");
    expect(find.findNoMatch.value).toBe(false);
    expect(find.findCountLabel.value).toBe("");
    doc.settle();
    await settle();
    expect(find.findNoMatch.value).toBe(true);
    expect(find.findCountLabel.value).toBe("0/0");
  });

  it("never adds a row to the find bar while a document counts, so typing does not make the page jump", async () => {
    const doc = fakeFrame("doc", [], { total: () => 2, manual: true });
    const { content } = mountMessage([doc.frame, " beta"]);
    const find = sessionOver(content, " beta");
    const bar = mount(FindBar, { props: { find, previewOpen: false }, global: { plugins: [i18n] } });
    find.openFind(false);

    // The status line is a full row of its own: every time it came or went, what stands below the bar moved.
    for (const query of ["al", "alp", "alph"]) {
      find.onFindQueryInput(query);
      await settle();
      expect(bar.find(".popup-find-status").exists()).toBe(false);
      expect(bar.get(".popup-find-count").text()).toBe("");
      expect(bar.get(".popup-find-count").classes()).not.toContain("empty");
    }

    doc.settle();
    await settle();
    expect(bar.find(".popup-find-status").exists()).toBe(false);
    expect(bar.get(".popup-find-count").text()).toBe("1/2");

    // An answer of "nothing" is the first moment the bar says so.
    find.onFindQueryInput("alphx");
    await settle();
    expect(bar.get(".popup-find-count").text()).toBe("");
    doc.settle({ total: 0, current: -1 });
    await settle();
    expect(bar.find(".popup-find-status").exists()).toBe(false);
    expect(bar.get(".popup-find-count").text()).toBe("0/0");
    expect(bar.get(".popup-find-count").classes()).toContain("empty");
  });

  it("ignores an answer that was overtaken, and one that belongs to an earlier query", async () => {
    const log: string[] = [];
    const doc = fakeFrame("doc", log, { total: (query) => query.length * 10, manual: true, late: true });
    const { content } = mountMessage(["alpha ", doc.frame]);
    const find = sessionOver(content, "alpha ");

    find.openFind(false);
    find.onFindQueryInput("al");
    await settle();
    find.onFindQueryInput("alp");
    await settle();
    expect(log).toEqual(["doc:find(al,false,false,-1)", "doc:find(alp,false,false,-1)"]);

    // The answer to "al" arrives after "alp" was typed: it is not the answer to what is searched now.
    doc.settle();
    await settle();
    expect(find.findTotal.value).toBe(1);
    expect(find.findStatus.value).toBe("ready");
    doc.settle(null);
    await settle();
    expect(find.findTotal.value).toBe(1);

    find.onFindQueryInput("alph");
    await settle();
    doc.settle();
    await settle();
    expect(find.findTotal.value).toBe(41);
  });

  it("counts again when the case option changes, and keeps the hit that was current if it survives", async () => {
    const log: string[] = [];
    const doc = fakeFrame("doc", log, { total: (_query, caseSensitive) => (caseSensitive ? 1 : 3) });
    const { content } = mountMessage(["alpha one ", doc.frame, " alpha two"]);
    const find = sessionOver(content, TEXT);

    find.openFind(false);
    find.onFindQueryInput("alpha");
    await settle();
    await find.goFind(1);
    await settle();
    expect(find.findCurrent.value).toBe(1);

    find.toggleFindCase();
    await settle();
    expect(log).toContain("doc:find(alpha,true,false,-1)");
    expect(find.findTotal.value).toBe(3);
  });

  it("does not ask a document that is not on show", async () => {
    const log: string[] = [];
    let shown = false;
    const doc = fakeFrame("doc", log, { total: () => 5, searchable: () => shown });
    const { content } = mountMessage(["alpha one ", doc.frame, " alpha two"]);
    const find = sessionOver(content, TEXT);

    find.openFind(false);
    find.onFindQueryInput("alpha");
    await settle();
    expect(find.findTotal.value).toBe(2);
    expect(log).toEqual([]);

    // It joins the search as soon as the page says it changed.
    shown = true;
    find.refreshFind();
    await settle();
    expect(log).toEqual(["doc:find(alpha,false,false,-1)"]);
    expect(find.findTotal.value).toBe(7);
  });

  it("scrolls the reading pane to the hit a document brought into view", async () => {
    const log: string[] = [];
    const doc = fakeFrame("doc", log, { total: () => 2, box: { top: 1000, height: 300 }, rect: { top: 50, height: 20 } });
    const { content } = mountMessage(["alpha one ", doc.frame, " alpha two"]);
    const scroll = scrollSpy(content);
    const find = sessionOver(content, TEXT);

    find.openFind(false);
    find.onFindQueryInput("alpha");
    await settle();
    const before = scroll.top();

    await find.goFind(1);
    await settle();
    // The hit is at 1050..1070 in a 0..600 pane: it ends up centred.
    expect(scroll.top() - before).toBe(1050 - (600 - 20) / 2);
  });

  it("falls back to the whole document when it does not say where its hit is", async () => {
    const doc = fakeFrame("doc", [], { total: () => 1, box: { top: 900, height: 100 } });
    const { content } = mountMessage(["alpha one ", doc.frame]);
    const scroll = scrollSpy(content);
    const find = sessionOver(content, "alpha one ");

    find.openFind(false);
    find.onFindQueryInput("alpha");
    await settle();
    const before = scroll.top();
    await find.goFind(1);
    await settle();
    expect(scroll.top() - before).toBe(900 - (600 - 100) / 2);
  });

  it("clears every document's highlights on close and ignores answers that arrive afterwards", async () => {
    const log: string[] = [];
    const doc = fakeFrame("doc", log, { total: () => 2, manual: true, late: true });
    const { content } = mountMessage(["alpha one ", doc.frame]);
    const find = sessionOver(content, "alpha one ");

    find.openFind(false);
    find.onFindQueryInput("alpha");
    await settle();
    find.closeFind();
    expect(log).toEqual(["doc:find(alpha,false,false,-1)", "doc:clear"]);

    doc.settle();
    await settle();
    expect(find.findActive.value).toBe(false);
    expect(find.findTotal.value).toBe(0);
    expect(log).toEqual(["doc:find(alpha,false,false,-1)", "doc:clear"]);
  });

  it("clears a document's highlights when the query is emptied, and asks again when it comes back", async () => {
    const log: string[] = [];
    const doc = fakeFrame("doc", log, { total: () => 2 });
    const { content } = mountMessage(["alpha one ", doc.frame]);
    const find = sessionOver(content, "alpha one ");

    find.openFind(false);
    find.onFindQueryInput("alpha");
    await settle();
    find.onFindQueryInput("");
    await settle();
    expect(log).toEqual(["doc:find(alpha,false,false,-1)", "doc:clear"]);
    find.onFindQueryInput("alpha");
    await settle();
    expect(log[log.length - 1]).toBe("doc:find(alpha,false,false,-1)");
    expect(find.findTotal.value).toBe(3);
  });

  it("never believes a document that claims an absurd number of hits", async () => {
    const doc = fakeFrame("doc", [], { total: () => 4_000_000_000 });
    const { content } = mountMessage(["alpha one ", doc.frame]);
    const find = sessionOver(content, "alpha one ");

    find.openFind(false);
    find.onFindQueryInput("alpha");
    await settle();
    expect(find.findTotal.value).toBe(50_001);
  });

  it("stops taking part once the page forgets the document", async () => {
    const log: string[] = [];
    const doc = fakeFrame("doc", log, { total: () => 2 });
    const { content, frames } = mountMessage(["alpha one ", doc.frame]);
    const find = sessionOver(content, "alpha one ");

    find.openFind(false);
    find.onFindQueryInput("alpha");
    await settle();
    expect(find.findTotal.value).toBe(3);

    clearFindFrame(frames[0]!);
    find.refreshFind();
    await settle();
    expect(find.findTotal.value).toBe(1);
  });

  describe("shortcuts typed inside a document", () => {
    it("⌘F opens find with the text selected there, and ⌘G / Esc work from inside the document", async () => {
      const log: string[] = [];
      const doc = fakeFrame("doc", log, { total: () => 2 });
      const { content } = mountMessage(["alpha one ", doc.frame, " alpha two"]);
      const find = sessionOver(content, TEXT);

      find.handleFrameKey(key("f"), "alpha");
      await settle();
      expect(find.findActive.value).toBe(true);
      expect(find.findQuery.value).toBe("alpha");
      expect(find.findTotal.value).toBe(4);

      find.handleFrameKey(key("g"), "");
      await settle();
      expect(find.findCurrent.value).toBe(1);
      find.handleFrameKey(key("g", { shiftKey: true }), "");
      await settle();
      expect(find.findCurrent.value).toBe(0);

      find.handleFrameKey(key("Escape"), "");
      expect(find.findActive.value).toBe(false);
    });

    it("keeps a query that is already there, and ignores keys that are not find shortcuts", async () => {
      const { content } = mountMessage(["alpha one", fakeFrame("doc", [], { total: () => 0 }).frame]);
      const find = sessionOver(content, "alpha one");

      find.handleFrameKey(key("g"), "");
      find.handleFrameKey(key("Escape"), "");
      find.handleFrameKey(key("f", { primary: false }), "alpha");
      find.handleFrameKey(key("f", { altKey: true }), "alpha");
      find.handleFrameKey(key("f", { shiftKey: true }), "alpha");
      expect(find.findActive.value).toBe(false);

      find.handleFrameKey(key("f"), "");
      expect(find.findActive.value).toBe(true);
      expect(find.findQuery.value).toBe("");
    });
  });
});
