// A picture is read asynchronously after a paste, a pick or a drop, and it is not in the answer until it has been read.
// A send in that gap would go out without it (and a note's "Received" would go out as a bare acknowledgement), so the
// page does not send while a picture is being read.
import { mount, flushPromises, type VueWrapper } from "@vue/test-utils";
import { createI18n } from "vue-i18n";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import en from "../../i18n/en";
import { desktopPlatform } from "../../lib/platform";
import type { PopupInit } from "../../lib/types";

const mocks = vi.hoisted(() => ({ invoke: vi.fn(), read: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: mocks.invoke, convertFileSrc: (path: string) => path }));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn(async () => () => {}) }));
vi.mock("@tauri-apps/api/window", () => ({ getCurrentWindow: () => ({ setAlwaysOnTop: vi.fn() }) }));
vi.mock("@tauri-apps/api/webview", () => ({ getCurrentWebview: () => ({ onDragDropEvent: async () => () => {} }) }));
vi.mock("@crabnebula/tauri-plugin-drag", () => ({ startDrag: vi.fn() }));
vi.mock("../../lib/theme", async (original) => ({
  ...(await original<typeof import("../../lib/theme")>()),
  fileToDataUrl: mocks.read,
}));
import PopupView from "../PopupView.vue";

if (typeof globalThis.CSS === "undefined") {
  (globalThis as unknown as { CSS: { escape: (s: string) => string } }).CSS = {
    escape: (s: string) => s.replace(/[^a-zA-Z0-9_-]/g, (c) => `\\${c}`),
  };
}

const PRIMARY: KeyboardEventInit = desktopPlatform === "mac" ? { metaKey: true } : { ctrlKey: true };
const PICTURE = "data:image/png;base64,cG5n";

const base = {
  theme: "light", alwaysOnTop: false, sourceName: "Codex", project: "/project", projectName: "project",
  language: "en", warm: true,
};

function ask(extras: Record<string, unknown> = {}): PopupInit {
  return { ...base,
    interaction: { type: "ask", request: { id: "a", isMarkdown: true, selectOnly: false, single: false, outputFormat: "text",
      message: { text: "", files: [] }, questions: [{ message: "Which one?", predefinedOptions: [] }], ...extras } },
  } as PopupInit;
}

function note(): PopupInit {
  return ask({
    async: true, replyMode: "interject", single: true, selectOnly: true,
    questions: [{ message: "", predefinedOptions: [{ text: "Received", recommended: false }] }],
  });
}

describe("sending while a picture is still being read", () => {
  const wrappers: VueWrapper[] = [];
  let interaction: PopupInit;
  // Finishes the oldest read that has not finished.
  let finish: (data?: string) => void;

  beforeEach(() => {
    vi.clearAllMocks();
    interaction = ask();
    const pending: Array<(data: string) => void> = [];
    finish = (data = PICTURE) => pending.shift()!(data);
    mocks.read.mockImplementation(() => new Promise<string>((resolve) => { pending.push(resolve); }));
    // The page keeps ⌘/Ctrl+Enter inert for a moment after a form appears (Date); the test moves past it by hand.
    vi.useFakeTimers({ toFake: ["Date"] });
    vi.stubGlobal("requestAnimationFrame", (f: FrameRequestCallback) => { queueMicrotask(() => f(0)); return 1; });
    vi.stubGlobal("cancelAnimationFrame", vi.fn());
    // jsdom lays nothing out and has no scrollIntoView, which a new thumbnail is scrolled into view with.
    Element.prototype.scrollIntoView = vi.fn();
    mocks.invoke.mockImplementation(async (command: string) => {
      switch (command) {
        case "popup_init": return interaction;
        case "popup_agent_resolved": return {};
        case "popup_update_state": return { available: false, pending: false };
        case "speech_available": return false;
        case "todos_list": return [];
        default: return false;
      }
    });
  });

  afterEach(() => {
    wrappers.splice(0).forEach((w) => { try { w.unmount(); } catch { /* already unmounted */ } });
    document.body.innerHTML = "";
    vi.useRealTimers();
    vi.unstubAllGlobals();
    delete (Element.prototype as { scrollIntoView?: unknown }).scrollIntoView;
  });

  async function mountRequest() {
    const wrapper = mount(PopupView, {
      attachTo: document.body,
      global: { plugins: [createI18n({ legacy: false, locale: "en", messages: { en } })] },
    });
    wrappers.push(wrapper);
    await flushPromises();
    vi.setSystemTime(Date.now() + 1000);
    return wrapper;
  }

  const calls = (command: string) => mocks.invoke.mock.calls.filter(([name]) => name === command).map(([, args]) => args);
  const submissions = () =>
    calls("submit_popup").map((args) => (args as { submission: { answers: { images: unknown[] }[] } }).submission);
  const press = (target: EventTarget, init: KeyboardEventInit) =>
    target.dispatchEvent(new KeyboardEvent("keydown", { bubbles: true, cancelable: true, ...init }));
  /** Pastes pictures, one per name, the way the clipboard hands them over. */
  const paste = async (...names: string[]) => {
    const event = new Event("paste", { bubbles: true, cancelable: true });
    const items = names.map((name) => {
      const file = new File(["png"], `${name}.png`, { type: "image/png" });
      return { kind: "file", type: "image/png", getAsFile: () => file };
    });
    Object.defineProperty(event, "clipboardData", { value: { items } });
    window.dispatchEvent(event);
    await flushPromises();
  };
  const sendButton = (w: VueWrapper) => w.find<HTMLButtonElement>(".footer .btn-primary, .footer .note-send");

  it("holds Send, by button and by key, until the picture has been read, and then sends it", async () => {
    const wrapper = await mountRequest();
    await wrapper.find("textarea").setValue("this one");
    await paste("shot");

    expect(sendButton(wrapper).attributes("disabled")).toBeDefined();
    press(wrapper.find("textarea").element, { key: "Enter", ...PRIMARY });
    await flushPromises();
    expect(calls("submit_popup")).toEqual([]);

    finish();
    await flushPromises();
    expect(sendButton(wrapper).attributes("disabled")).toBeUndefined();
    await sendButton(wrapper).trigger("click");
    await flushPromises();
    expect(submissions()).toHaveLength(1);
    expect(submissions()[0].answers[0].images).toHaveLength(1);
  });

  it("waits for every picture of a paste of several", async () => {
    const wrapper = await mountRequest();
    await wrapper.find("textarea").setValue("these");
    await paste("one", "two");

    finish();
    await flushPromises();
    // One of the two has been read: the other is still on its way.
    expect(sendButton(wrapper).attributes("disabled")).toBeDefined();

    finish();
    await flushPromises();
    expect(sendButton(wrapper).attributes("disabled")).toBeUndefined();
    await sendButton(wrapper).trigger("click");
    await flushPromises();
    expect(submissions()[0].answers[0].images).toHaveLength(2);
  });

  it("does not let a note's Received go out as a bare acknowledgement while its picture is read", async () => {
    interaction = note();
    const wrapper = await mountRequest();
    await paste("shot");

    expect(sendButton(wrapper).attributes("disabled")).toBeDefined();
    press(wrapper.find("textarea").element, { key: "Enter", ...PRIMARY });
    await flushPromises();
    expect(calls("submit_popup")).toEqual([]);

    finish();
    await flushPromises();
    expect(sendButton(wrapper).attributes("disabled")).toBeUndefined();
    await sendButton(wrapper).trigger("click");
    await flushPromises();
    expect(submissions()).toHaveLength(1);
    expect(submissions()[0].answers[0].images).toHaveLength(1);
  });
});
