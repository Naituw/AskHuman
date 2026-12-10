import { afterEach, describe, expect, it, vi } from "vitest";
import { findHighlightableHits } from "./findInDom";
import type { HtmlFindKey } from "./htmlFind";
import { attachInlineHtmlFind } from "./inlineHtmlFind";

/** A card: a canvas holding a frame, whose window records what the host says to it. */
function setup() {
  const canvas = document.createElement("div");
  const iframe = document.createElement("iframe");
  canvas.append(iframe);
  const segment = document.createElement("div");
  segment.append(document.createTextNode("before "), canvas, document.createTextNode(" after"));
  document.body.append(segment);
  const sent: Array<Record<string, unknown>> = [];
  vi.spyOn(iframe.contentWindow!, "postMessage").mockImplementation(((message: Record<string, unknown>) => {
    sent.push(message);
  }) as Window["postMessage"]);
  const onReady = vi.fn();
  const keys: Array<{ key: HtmlFindKey; selection: string }> = [];
  const find = attachInlineHtmlFind({
    iframe,
    canvas,
    nonce: "n1",
    onReady,
    onKey: (key, selection) => keys.push({ key, selection }),
  });
  const say = (data: Record<string, unknown>, nonce = "n1") => find.receive({ ...data, nonce });
  const frames = () => findHighlightableHits(segment, "x", false).frames;
  return { canvas, iframe, segment, sent, onReady, keys, find, say, frames };
}

afterEach(() => {
  vi.restoreAllMocks();
  document.body.innerHTML = "";
});

describe("attachInlineHtmlFind", () => {
  it("offers the card to the page's find only once its runtime is up and while it is on show", () => {
    const { canvas, say, frames, onReady } = setup();
    expect(frames()).toHaveLength(0);

    expect(say({ type: "ah-html-find-ready" })).toBe(true);
    expect(onReady).toHaveBeenCalledTimes(1);
    expect(frames()).toHaveLength(1);
    // It stands where it is in the text: after "before ".
    expect(frames()[0]!.offset).toBe("before ".length);

    canvas.hidden = true;
    expect(frames()).toHaveLength(0);
    canvas.hidden = false;
    expect(frames()).toHaveLength(1);
  });

  it("searches the document with its nonce and reads the answers it sends back", async () => {
    const { say, frames, sent, iframe } = setup();
    say({ type: "ah-html-find-ready" });
    const card = frames()[0]!.frame;

    const counted = card.find("x", false, false, -1);
    expect(sent).toHaveLength(1);
    expect(sent[0]).toMatchObject({ type: "ah-html-find", nonce: "n1", query: "x", caseSensitive: false, navigate: false, current: -1 });
    say({ type: "ah-html-find-result", seq: sent[0]!.seq, total: 3, current: -1 });
    await expect(counted).resolves.toEqual({ total: 3, current: -1 });

    const selected = card.select(2, true);
    expect(sent[1]).toMatchObject({ type: "ah-html-find-select", nonce: "n1", index: 2, navigate: true });
    say({ type: "ah-html-find-result", seq: sent[1]!.seq, total: 3, current: 2, rect: { top: 10, left: 0, width: 20, height: 12 } });
    await expect(selected).resolves.toEqual({ total: 3, current: 2, rect: { top: 10, left: 0, width: 20, height: 12 } });

    iframe.getBoundingClientRect = () => new DOMRect(0, 400, 300, 200);
    expect(card.bounds()).toMatchObject({ top: 400, height: 200 });

    card.findClear();
    expect(sent[2]).toMatchObject({ type: "ah-html-find-clear", nonce: "n1" });
  });

  it("hands the page the shortcuts typed in the document, with what is selected there", () => {
    const { say, keys } = setup();
    say({ type: "ah-html-find-ready" });
    say({ type: "ah-html-find-selection", text: "chosen words" });
    say({ type: "ah-html-find-key", key: "f", metaKey: true });
    say({ type: "ah-html-find-key", key: "f", metaKey: true }, "forged");
    expect(keys).toEqual([{ key: { key: "f", metaKey: true, ctrlKey: false, shiftKey: false, altKey: false }, selection: "chosen words" }]);
  });

  it("ignores messages that are not about find, and ones carrying another nonce", () => {
    const { say, onReady } = setup();
    expect(say({ type: "ah-sandbox-height", height: 120 })).toBe(false);
    expect(say({ type: "ah-html-find-ready" }, "forged")).toBe(false);
    expect(onReady).not.toHaveBeenCalled();
  });

  it("leaves the page's find, and stops talking, once the card is disposed", async () => {
    const { find, say, frames, sent } = setup();
    say({ type: "ah-html-find-ready" });
    const card = frames()[0]!.frame;

    find.dispose();
    expect(frames()).toHaveLength(0);
    await expect(card.find("x", false, false, -1)).resolves.toBeNull();
    expect(say({ type: "ah-html-find-ready" })).toBe(false);
    expect(sent).toEqual([]);
  });

  it("is no longer searchable, and says nothing, once the card left the page", async () => {
    const { segment, say, frames, sent } = setup();
    say({ type: "ah-html-find-ready" });
    const card = frames()[0]!.frame;

    segment.remove();
    expect(card.searchable()).toBe(false);
    await expect(card.find("x", false, false, -1)).resolves.toBeNull();
    expect(sent).toEqual([]);
  });
});
