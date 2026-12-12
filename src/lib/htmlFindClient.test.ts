// @vitest-environment node
import { describe, expect, it, vi } from "vitest";
import type { HtmlFindKey } from "./htmlFind";
import { createHtmlFindClient } from "./htmlFindClient";

function setup(options: { enabled?: boolean } = {}) {
  const sent: Array<Record<string, unknown>> = [];
  const win = { postMessage: vi.fn((message: Record<string, unknown>) => { sent.push(message); }) } as unknown as Window;
  const state = { nonce: "n1", enabled: options.enabled ?? true, win: win as Window | null };
  const keys: HtmlFindKey[] = [];
  const onReady = vi.fn();
  const client = createHtmlFindClient({
    target: () => state.win,
    nonce: () => state.nonce,
    enabled: () => state.enabled,
    onKey: (key) => keys.push(key),
    onReady,
  });
  const say = (data: Record<string, unknown>, nonce = state.nonce) => client.receive({ ...data, nonce });
  return { client, sent, state, keys, onReady, say };
}

describe("createHtmlFindClient", () => {
  it("holds a search until the document is ready, then sends it once with the document's nonce", async () => {
    const { client, sent, say } = setup();
    const pending = client.find("foo", false, true, 0);
    expect(sent).toEqual([]);

    say({ type: "ah-html-find-ready" });
    expect(sent).toHaveLength(1);
    expect(sent[0]).toMatchObject({ type: "ah-html-find", nonce: "n1", query: "foo", caseSensitive: false, navigate: true, current: 0 });

    say({ type: "ah-html-find-result", seq: sent[0].seq, total: 3, current: 1 });
    await expect(pending).resolves.toEqual({ total: 3, current: 1 });
  });

  it("answers null to a request a newer one overtook, and ignores the old answer", async () => {
    const { client, sent, say } = setup();
    say({ type: "ah-html-find-ready" });
    const first = client.find("fo", false, false, -1);
    const second = client.find("foo", false, false, -1);
    await expect(first).resolves.toBeNull();
    expect(sent.map((m) => m.query)).toEqual(["fo", "foo"]);

    say({ type: "ah-html-find-result", seq: sent[0].seq, total: 9, current: -1 });
    say({ type: "ah-html-find-result", seq: sent[1].seq, total: 2, current: -1 });
    await expect(second).resolves.toEqual({ total: 2, current: -1 });
  });

  it("selects a hit of the last search, and hands back where it sits", async () => {
    const { client, sent, say } = setup();
    say({ type: "ah-html-find-ready" });
    await expect(client.select(1, true)).resolves.toBeNull();
    expect(sent).toEqual([]);

    const found = client.find("foo", true, false, -1);
    say({ type: "ah-html-find-result", seq: sent[0].seq, total: 4, current: -1 });
    await found;
    const picked = client.select(2, true);
    expect(sent[1]).toMatchObject({ type: "ah-html-find-select", nonce: "n1", index: 2, navigate: true });
    say({ type: "ah-html-find-result", seq: sent[1].seq, total: 4, current: 2, rect: { top: 30, left: 4, width: 50, height: 18 } });
    await expect(picked).resolves.toEqual({ total: 4, current: 2, rect: { top: 30, left: 4, width: 50, height: 18 } });
  });

  it("steps through hits only once there is a search to step through", async () => {
    const { client, sent, say } = setup();
    say({ type: "ah-html-find-ready" });
    await expect(client.findGo(1)).resolves.toBeNull();
    expect(sent).toEqual([]);

    const found = client.find("foo", false, false, 0);
    say({ type: "ah-html-find-result", seq: sent[0].seq, total: 3, current: 0 });
    await found;
    const step = client.findGo(-1);
    expect(sent[1]).toMatchObject({ type: "ah-html-find-go", delta: -1 });
    say({ type: "ah-html-find-result", seq: sent[1].seq, total: 3, current: 2 });
    await expect(step).resolves.toEqual({ total: 3, current: 2 });
  });

  it("restores the search quietly in a reloaded document before a step that was waiting", async () => {
    const { client, sent, say } = setup();
    say({ type: "ah-html-find-ready" });
    const found = client.find("foo", true, true, 1);
    say({ type: "ah-html-find-result", seq: sent[0].seq, total: 4, current: 2 });
    await found;

    client.reset();
    expect(client.ready()).toBe(false);
    const picked = client.select(3, false);
    expect(sent).toHaveLength(1);

    say({ type: "ah-html-find-ready" });
    expect(sent.slice(1)).toMatchObject([
      { type: "ah-html-find", query: "foo", caseSensitive: true, navigate: false, current: 2 },
      { type: "ah-html-find-select", index: 3, navigate: false },
    ]);
    say({ type: "ah-html-find-result", seq: sent[2].seq, total: 4, current: 3 });
    await expect(picked).resolves.toEqual({ total: 4, current: 3 });
  });

  it("does not restore a search the reloaded document is about to be asked for anyway", async () => {
    const { client, sent, say } = setup();
    say({ type: "ah-html-find-ready" });
    const found = client.find("foo", false, false, 0);
    say({ type: "ah-html-find-result", seq: sent[0].seq, total: 4, current: 0 });
    await found;

    client.reset();
    const again = client.find("fool", false, false, -1);
    say({ type: "ah-html-find-ready" });
    expect(sent.slice(1).map((m) => m.query)).toEqual(["fool"]);
    say({ type: "ah-html-find-result", seq: sent[1].seq, total: 0, current: -1 });
    await expect(again).resolves.toEqual({ total: 0, current: -1 });
  });

  it("clears the document, settles what was pending and forgets the search", async () => {
    const { client, sent, say } = setup();
    say({ type: "ah-html-find-ready" });
    const pending = client.find("foo", false, true, 0);
    client.findClear();
    await expect(pending).resolves.toBeNull();
    expect(sent.map((m) => m.type)).toEqual(["ah-html-find", "ah-html-find-clear"]);

    client.reset();
    say({ type: "ah-html-find-ready" });
    expect(sent).toHaveLength(2);
    await expect(client.select(0, false)).resolves.toBeNull();
  });

  it("tells the host once when a document's runtime comes up, not for every repeat", () => {
    const { client, onReady, say } = setup();
    expect(client.ready()).toBe(false);
    say({ type: "ah-html-find-ready" });
    say({ type: "ah-html-find-ready" });
    expect(onReady).toHaveBeenCalledTimes(1);
    expect(client.ready()).toBe(true);

    client.reset();
    say({ type: "ah-html-find-ready" });
    expect(onReady).toHaveBeenCalledTimes(2);
  });

  it("keeps the latest selection and the shortcut keys the document forwards, and nothing forged", () => {
    const { client, keys, say } = setup();
    expect(client.findSelection()).toBe("");
    expect(say({ type: "ah-html-find-selection", text: "chosen words" })).toBe(true);
    expect(client.findSelection()).toBe("chosen words");
    expect(say({ type: "ah-html-find-selection", text: "other" }, "forged")).toBe(false);
    expect(client.findSelection()).toBe("chosen words");

    say({ type: "ah-html-find-key", key: "g", metaKey: true, shiftKey: true });
    say({ type: "ah-html-find-key", key: "f", metaKey: true }, "forged");
    say({ type: "ah-html-find-key", key: "Delete", metaKey: true });
    expect(keys).toEqual([{ key: "g", metaKey: true, ctrlKey: false, shiftKey: true, altKey: false }]);

    client.reset();
    expect(client.findSelection()).toBe("");
  });

  it("leaves messages that are not the find runtime's to the caller", () => {
    const { client } = setup();
    expect(client.receive({ type: "ah-html-height", nonce: "n1", height: 120 })).toBe(false);
    expect(client.receive("hello")).toBe(false);
    expect(client.receive(null)).toBe(false);
  });

  it("neither searches nor listens without the runtime", async () => {
    const { client, sent, keys, state, say } = setup({ enabled: false });
    await expect(client.find("foo", false, true, 0)).resolves.toBeNull();
    await expect(client.findGo(1)).resolves.toBeNull();
    await expect(client.select(0, true)).resolves.toBeNull();
    expect(say({ type: "ah-html-find-ready" })).toBe(false);
    expect(say({ type: "ah-html-find-key", key: "f", metaKey: true })).toBe(false);
    expect(sent).toEqual([]);
    expect(keys).toEqual([]);
    expect(state.enabled).toBe(false);
    expect(client.ready()).toBe(false);
  });

  it("sends nothing while the frame has no window or the document has no nonce", async () => {
    const { client, sent, state, say } = setup();
    say({ type: "ah-html-find-ready" });
    state.win = null;
    void client.find("foo", false, true, 0);
    expect(sent).toEqual([]);
    state.win = { postMessage: (message: Record<string, unknown>) => { sent.push(message); } } as unknown as Window;
    state.nonce = "";
    void client.find("bar", false, true, 0);
    expect(sent).toEqual([]);
  });

  it("settles a waiting request with null when the frame goes away, and refuses new ones", async () => {
    const { client } = setup();
    const pending = client.find("foo", false, true, 0);
    client.dispose();
    await expect(pending).resolves.toBeNull();
    await expect(client.find("bar", false, true, 0)).resolves.toBeNull();
    expect(client.receive({ type: "ah-html-find-ready", nonce: "n1" })).toBe(false);
  });
});
