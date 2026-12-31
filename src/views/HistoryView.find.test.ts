// The History window's in-page find, end to end through the window itself: the bar over the record, what it
// searches, the HTML cards in the text, the record switching under an open bar, and the attachment panel's own bar.
import { flushPromises, mount, type VueWrapper } from "@vue/test-utils";
import { nextTick } from "vue";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import type { HistoryEntry } from "../lib/types";

// jsdom has no CSS.escape; the segment ids here are plain identifiers, so a minimal escape suffices.
if (typeof globalThis.CSS === "undefined") {
  (globalThis as unknown as { CSS: { escape: (s: string) => string } }).CSS = {
    escape: (s: string) => s.replace(/[^a-zA-Z0-9_-]/g, c => `\\${c}`),
  };
}

const mocks = vi.hoisted(() => ({
  entries: [] as HistoryEntry[],
  invoke: vi.fn(),
  listeners: new Map<string, (event: { payload: unknown }) => void>(),
  docs: new Map<string, string>(),
  tokens: 0,
}));
vi.mock("@tauri-apps/api/core", () => ({
  invoke: mocks.invoke,
  convertFileSrc: (token: string, scheme: string) => `${scheme}://localhost/${token}`,
}));
vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(async (name: string, handler: (event: { payload: unknown }) => void) => {
    mocks.listeners.set(name, handler);
    return () => { mocks.listeners.delete(name); };
  }),
}));
vi.mock("@tauri-apps/api/webviewWindow", () => ({ getCurrentWebviewWindow: () => ({ close: vi.fn(async () => {}) }) }));
vi.mock("@crabnebula/tauri-plugin-drag", () => ({ startDrag: vi.fn(async () => {}) }));
vi.mock("../lib/ipc", async () => ({
  clearAllHistory: vi.fn(async () => 0),
  deleteHistoryEntries: vi.fn(async () => 0),
  ...(await import("./history/testHistoryAdapter")).createHistoryAdapter(() => mocks.entries),
  historyInit: vi.fn(async () => ({ theme: "light", lang: "en", project: "", projectName: "" })),
  resolveHistorySessionTitles: vi.fn(async () => []),
  resolveHistoryTitleTimelines: vi.fn(async () => []),
  searchSessionTitles: vi.fn(async () => []),
  fileIconDataUrl: vi.fn(async () => ""),
  openPath: vi.fn(async () => {}),
  readImageDataUrl: vi.fn(async () => ""),
  showAttachmentMenu: vi.fn(async () => {}),
  popupPreviewLink: vi.fn(),
  htmlSandboxRegister: vi.fn(async (html: string) => {
    const token = `tok-${++mocks.tokens}`;
    mocks.docs.set(token, html);
    return token;
  }),
  htmlSandboxRelease: vi.fn(async (token: string) => { mocks.docs.delete(token); }),
  localImageCreateScope: vi.fn(async () => "scope"),
  localImagePrepare: vi.fn(async (_scope: string, path: string) => ({ token: path, width: 10, height: 10 })),
  localImageReleaseAsset: vi.fn(async () => {}),
  localImageReleaseScope: vi.fn(async () => {}),
}));
import HistoryView from "./HistoryView.vue";
import { i18n } from "../i18n";
import { HTML_SANDBOX_SCHEME } from "../lib/htmlSandbox";
import { markdownReady } from "../lib/markdown";
import { desktopPlatform } from "../lib/platform";

const mod = desktopPlatform === "mac" ? { metaKey: true } : { ctrlKey: true };

function entryOf(id: string, extra: Partial<HistoryEntry> = {}): HistoryEntry {
  return {
    id, timestampMs: 1_700_000_000_000, project: "", source: "", channel: "popup", action: "send", isMarkdown: true,
    message: { text: "", files: [] }, questions: [], answers: [], ...extra,
  };
}
// Seven "needle"s: the message, a file name, the question, an option, the reply and two in a note. "Question",
// "Reply" and "Notes" are the window's own words around them.
const rich = () => entryOf("rich", {
  message: { text: "A needle in **markdown**", files: [{ path: "/tmp/one.md", name: "needle-file.md", size: 5, isImage: false }] },
  questions: [{ message: "Second needle", predefinedOptions: [{ text: "needle option", recommended: true }, { text: "other", recommended: false }] }],
  answers: [{ selectedOptions: ["needle option"], userInput: "my needle reply", images: [], files: [] }],
  annotations: [{ quote: "A needle", note: "needle note" }],
});
const plain = () => entryOf("plain", { isMarkdown: false, timestampMs: 1_600_000_000_000, message: { text: "plain needle only", files: [] } });
const CARD = ["Intro text", "", "```html preview", "<p>chart</p>", "```", "", "Outro chart"].join("\n");
// The card sits in the question, not in the message: the question's text is marked as a block, the message's own.

let wrapper: VueWrapper | undefined;
async function mountHistory() {
  wrapper = mount(HistoryView, { attachTo: document.body, global: { plugins: [i18n] } });
  await flushPromises();
  await flushPromises();
  return wrapper;
}
async function publish(layout: { revision: number; side: "closed" | "right" | "inside"; mainWidth: number }) {
  mocks.listeners.get("history-preview-layout")!({ payload: { mainHeight: 620, ...layout } });
  await nextTick();
  await vi.dynamicImportSettled();
}
function click(target: Element) {
  target.dispatchEvent(new MouseEvent("click", { bubbles: true, detail: 1 }));
}
function pressKey(key: string, init: KeyboardEventInit = {}) {
  const event = new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true, ...init });
  window.dispatchEvent(event);
  return event;
}
async function type(view: VueWrapper, text: string) {
  const input = view.get<HTMLInputElement>(".popup-find-input");
  input.element.value = text;
  await input.trigger("input");
  await flushPromises();
}
const count = (view: VueWrapper) => view.get(".popup-find-count").text();
const marks = (view: VueWrapper, scope = ".detail-pane") => view.findAll(`${scope} mark[data-popup-find]`).length;

// The runtime of an embedded HTML card, as MarkdownContent talks to it.
function frameOf(view: VueWrapper) { return view.get("iframe.html-preview-frame").element as HTMLIFrameElement; }
function documentOf(view: VueWrapper): string {
  const src = frameOf(view).getAttribute("src") ?? "";
  return mocks.docs.get(src.slice(`${HTML_SANDBOX_SCHEME}://localhost/`.length)) ?? "";
}
function say(view: VueWrapper, data: Record<string, unknown>) {
  const nonce = /initAskHumanHtmlFind\(\{ nonce: "([^"]+)"/.exec(documentOf(view))?.[1] ?? "";
  window.dispatchEvent(new MessageEvent("message", { data: { ...data, nonce }, source: frameOf(view).contentWindow }));
}

beforeAll(() => markdownReady);
beforeEach(() => {
  vi.clearAllMocks(); mocks.listeners.clear(); mocks.docs.clear(); mocks.tokens = 0; document.body.replaceChildren();
  i18n.global.locale.value = "en";
  mocks.entries = [rich(), plain()];
  mocks.invoke.mockImplementation(async (command: string, args: Record<string, unknown>) => {
    if (command === "popup_preview_prepare" || command === "popup_preview_layout") {
      return { revision: args.version, side: args.open ? "right" : "closed", mainWidth: 600, mainHeight: 620 };
    }
    if (command === "popup_preview_read") {
      return { requestId: args.requestId, index: args.index, generation: args.generation, content: { kind: "text", text: "file body" } };
    }
    return undefined;
  });
  vi.stubGlobal("requestAnimationFrame", (callback: FrameRequestCallback) => { callback(0); return 1; });
});
afterEach(() => { wrapper?.unmount(); wrapper = undefined; vi.unstubAllGlobals(); });

describe("history window find over the record", () => {
  it("opens a bar over the record, finds every text of it and nothing of the window's own words", async () => {
    const view = await mountHistory();
    expect(view.find(".popup-find-bar").exists()).toBe(false);
    expect(pressKey("f", mod).defaultPrevented).toBe(true);
    await flushPromises();

    // The bar sits above the pane that scrolls the record, named for what it searches.
    const column = view.get(".detail-column");
    expect(Array.from(column.element.children).map(child => child.className)).toEqual(["detail-find", "detail-pane"]);
    const bar = view.get(".detail-find .popup-find-bar");
    expect(bar.attributes("aria-label")).toBe("Find in this record");
    expect(bar.get(".popup-find-scope option[value='question']").text()).toBe("This record");

    await type(view, "needle");
    expect(count(view)).toBe("1/7");
    expect(marks(view)).toBe(7);
    // The words around the text are not searched: a label is not a reply.
    await type(view, "question");
    expect(count(view)).toBe("0/0");
    await type(view, "reply");
    expect(count(view)).toBe("1/1");
    expect(view.get(".detail-pane mark[data-popup-find]").element.closest(".reply-text")).not.toBeNull();

    expect(pressKey("Escape").defaultPrevented).toBe(true);
    await flushPromises();
    expect(view.find(".popup-find-bar").exists()).toBe(false);
    expect(marks(view)).toBe(0);
  });

  it("steps through the hits with ⌘G / ⇧⌘G and Enter, wrapping round", async () => {
    const view = await mountHistory();
    pressKey("f", mod);
    await flushPromises();
    await type(view, "needle");
    pressKey("g", mod);
    await flushPromises();
    expect(count(view)).toBe("2/7");
    pressKey("g", { ...mod, shiftKey: true });
    pressKey("g", { ...mod, shiftKey: true });
    await flushPromises();
    expect(count(view)).toBe("7/7");
    expect(view.findAll(".detail-pane mark.popup-find-hit-current")).toHaveLength(1);
    await view.get(".popup-find-input").trigger("keydown", { key: "Enter" });
    await flushPromises();
    expect(count(view)).toBe("1/7");
  });

  it("keeps the bar and its words when another record is chosen, and starts at that record's first hit", async () => {
    const view = await mountHistory();
    pressKey("f", mod);
    await flushPromises();
    await type(view, "needle");
    pressKey("g", mod);
    await flushPromises();
    expect(count(view)).toBe("2/7");

    const findBar = view.get(".popup-find-bar").element;
    click(view.findAll(".entry")[1].element);
    await flushPromises();
    expect(view.find(".popup-find-bar").element).toBe(findBar);
    expect(document.activeElement).toBe(view.get(".entry-list").element);
    expect(view.get<HTMLInputElement>(".popup-find-input").element.value).toBe("needle");
    expect(count(view)).toBe("1/1");
    expect(marks(view)).toBe(1);

    click(view.findAll(".entry")[0].element);
    await flushPromises();
    expect(count(view)).toBe("1/7");
  });

  it("takes no find shortcut while the delete confirmation is up", async () => {
    const view = await mountHistory();
    await view.get(".clear-btn").trigger("click");
    await view.findAll(".clear-menu button")[0].trigger("click");
    expect(view.find(".overlay").exists()).toBe(true);
    expect(pressKey("f", mod).defaultPrevented).toBe(false);
    expect(view.find(".popup-find-bar").exists()).toBe(false);
  });

  it("fills the bar with the words selected in the record", async () => {
    const view = await mountHistory();
    const reply = view.get(".detail-pane .reply-text").element;
    const range = document.createRange();
    range.selectNodeContents(reply);
    const selection = window.getSelection()!;
    selection.removeAllRanges(); selection.addRange(range);
    pressKey("f", mod);
    await flushPromises();
    expect(view.get<HTMLInputElement>(".popup-find-input").element.value).toBe("my needle reply");
    selection.removeAllRanges();
  });
});

describe("history window find over an HTML card in the record", () => {
  beforeEach(() => {
    mocks.entries = [entryOf("card", {
      message: { text: "Message chart", files: [] },
      questions: [{ message: CARD, predefinedOptions: [] }],
      answers: [{ selectedOptions: [], userInput: null, images: [], files: [] }],
    })];
  });

  it("counts the card's hits with the text around it, and hands the card its searches", async () => {
    const view = await mountHistory();
    // The card carries the runtime because the record's text is marked for find, though not on the card's own element.
    expect(documentOf(view)).toContain("data-ah-sandbox-find");
    say(view, { type: "ah-html-find-ready" });
    const posted = vi.spyOn(frameOf(view).contentWindow!, "postMessage");

    pressKey("f", mod);
    await flushPromises();
    await type(view, "chart");
    // Not "no match" while the card is still counting; the two texts already count.
    expect(count(view)).toBe("1/2");
    const request = posted.mock.calls.map(call => call[0] as Record<string, unknown>).find(message => message.type === "ah-html-find")!;
    expect(request).toMatchObject({ query: "chart", nonce: expect.any(String) });
    say(view, { type: "ah-html-find-result", seq: request.seq, total: 2, current: -1 });
    await flushPromises();
    // The hit the reader is on stays where it is; the card's two stand between the two texts, in reading order.
    expect(count(view)).toBe("1/4");
    expect(marks(view)).toBe(2);
    // Stepping on goes to the card's first hit, which the card is told to show.
    pressKey("g", mod);
    await flushPromises();
    expect(count(view)).toBe("2/4");
    expect(view.findAll(".detail-pane mark.popup-find-hit-current")).toHaveLength(0);
    expect(posted.mock.calls.map(call => call[0] as Record<string, unknown>)).toContainEqual(
      expect.objectContaining({ type: "ah-html-find-select", index: 0, navigate: true }),
    );
  });

  it("opens the bar from a find shortcut typed inside the card, with what is selected there", async () => {
    const view = await mountHistory();
    say(view, { type: "ah-html-find-ready" });
    say(view, { type: "ah-html-find-selection", text: "chosen" });
    say(view, { type: "ah-html-find-key", key: "f", metaKey: mod.metaKey ?? false, ctrlKey: mod.ctrlKey ?? false });
    await flushPromises();
    expect(view.get<HTMLInputElement>(".popup-find-input").element.value).toBe("chosen");
  });
});

describe("history window find over the attachment panel", () => {
  async function openPanel(view: VueWrapper) {
    click(view.get(".attachment").element);
    await flushPromises();
    await publish({ revision: 50, side: "right", mainWidth: 640 });
    await flushPromises();
  }

  it("offers the panel's own bar, searching the file on show", async () => {
    const view = await mountHistory();
    await openPanel(view);
    await view.get(".attachment-preview-find").trigger("click");
    await flushPromises();
    // One session, one bar: in the panel, not over the record.
    expect(view.find(".detail-find").exists()).toBe(false);
    expect(view.findAll(".popup-find-bar")).toHaveLength(1);
    expect(view.find(".attachment-preview .popup-find-bar").exists()).toBe(true);

    await type(view, "body");
    expect(count(view)).toBe("1/1");
    expect(marks(view, ".attachment-preview")).toBe(1);
  });

  it("goes to whichever of the record and the panel the reader last worked in", async () => {
    const view = await mountHistory();
    await openPanel(view);
    // The panel just opened: it is where ⌘F goes.
    pressKey("f", mod);
    await flushPromises();
    expect(view.find(".attachment-preview .popup-find-bar").exists()).toBe(true);
    expect(view.find(".detail-find").exists()).toBe(false);

    // A click on the record moves it there, the bar with it.
    view.get(".detail-pane").element.dispatchEvent(new MouseEvent("pointerdown", { bubbles: true }));
    pressKey("f", mod);
    await flushPromises();
    expect(view.find(".detail-find .popup-find-bar").exists()).toBe(true);
    expect(view.find(".attachment-preview .popup-find-bar").exists()).toBe(false);

    // Escape closes the bar first, and then the panel.
    expect(pressKey("Escape").defaultPrevented).toBe(true);
    await flushPromises();
    expect(view.find(".popup-find-bar").exists()).toBe(false);
    expect(view.find(".attachment-preview").exists()).toBe(true);
    expect(pressKey("Escape").defaultPrevented).toBe(true);
    await flushPromises();
    await publish({ revision: 51, side: "closed", mainWidth: 900 });
    expect(view.find(".attachment-preview").exists()).toBe(false);
  });

  it("gives the bar up when the panel goes, whatever it was searching", async () => {
    const view = await mountHistory();
    await openPanel(view);
    pressKey("f", mod);
    await flushPromises();
    expect(view.find(".attachment-preview .popup-find-bar").exists()).toBe(true);
    click(view.findAll(".entry")[1].element);
    await flushPromises();
    expect(view.find(".popup-find-bar").exists()).toBe(false);
  });
});
