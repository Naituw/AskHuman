// The `@` of the reply box inside the real popup (docs/specs/todo-collaboration.md D9): typing it lists the project's
// todos, the keys choose among them before any other shortcut of the popup, and the answer that goes out carries the
// link of the todo as text, a pointer and nothing else.
import { computed, ref } from "vue";
import { mount, flushPromises, type VueWrapper } from "@vue/test-utils";
import { createI18n } from "vue-i18n";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import en from "../../i18n/en";
import { desktopPlatform } from "../../lib/platform";
import type { AskRequest, PopupInit, TodoEntry } from "../../lib/types";
import type { PopupScope } from "./usePopupCore";

const mocks = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: mocks.invoke, convertFileSrc: (path: string) => path }));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn(async () => () => {}) }));
vi.mock("@tauri-apps/api/window", () => ({ getCurrentWindow: () => ({ setAlwaysOnTop: vi.fn() }) }));
vi.mock("@tauri-apps/api/webview", () => ({ getCurrentWebview: () => ({ onDragDropEvent: async () => () => {} }) }));
vi.mock("@crabnebula/tauri-plugin-drag", () => ({ startDrag: vi.fn() }));
import PopupView from "../PopupView.vue";

// jsdom has no CSS.escape, which the in-page find uses to address its segments.
if (typeof globalThis.CSS === "undefined") {
  (globalThis as unknown as { CSS: { escape: (s: string) => string } }).CSS = {
    escape: (s: string) => s.replace(/[^a-zA-Z0-9_-]/g, (c) => `\\${c}`),
  };
}

const PRIMARY: KeyboardEventInit = desktopPlatform === "mac" ? { metaKey: true } : { ctrlKey: true };
const ID_A = "00000000-0000-4000-8000-00000000000a";
const ID_B = "00000000-0000-4000-8000-00000000000b";

const base = {
  theme: "light", alwaysOnTop: false, sourceName: "Codex", project: "/project", projectName: "project",
  language: "en", warm: true,
};

function ask(id: string, questions = 1, extras: Partial<AskRequest> = {}): PopupInit {
  return { ...base,
    interaction: { type: "ask", request: { id, isMarkdown: true, selectOnly: false, single: false, outputFormat: "text",
      message: { text: "", files: [] },
      questions: Array.from({ length: questions }, (_, i) => ({ message: `Question ${i + 1}`, predefinedOptions: [] })),
      ...extras } },
  } as PopupInit;
}

const todo = (id: string, text: string): TodoEntry => ({ id, text, createdAtMs: 1 });

describe("the @ in the reply box of the popup", () => {
  const wrappers: VueWrapper[] = [];
  let init: PopupInit;
  let overrides: Record<string, unknown>;
  let store: TodoEntry[];

  beforeEach(() => {
    vi.clearAllMocks();
    init = ask("a");
    overrides = {};
    store = [todo(ID_A, "Add a draft migration test"), todo(ID_B, "Update the release notes")];
    vi.useFakeTimers({ toFake: ["Date", "setTimeout", "clearTimeout"] });
    vi.stubGlobal("requestAnimationFrame", (f: FrameRequestCallback) => { queueMicrotask(() => f(0)); return 1; });
    vi.stubGlobal("cancelAnimationFrame", vi.fn());
    // A page of several questions watches which one is on screen.
    vi.stubGlobal("IntersectionObserver", class {
      observe() {}
      unobserve() {}
      disconnect() {}
    });
    mocks.invoke.mockImplementation(async (command: string) => {
      switch (command) {
        case "popup_init": return { ...init, ...overrides };
        case "popup_agent_resolved": return {};
        case "popup_update_state": return { available: false, pending: false };
        case "speech_available": return false;
        case "todos_list": return store.map((entry) => ({ ...entry }));
        default: return false;
      }
    });
  });

  afterEach(() => {
    wrappers.splice(0).forEach((w) => { try { w.unmount(); } catch { /* already unmounted */ } });
    document.body.innerHTML = "";
    vi.useRealTimers();
    vi.unstubAllGlobals();
  });

  async function mountRequest(scoped = false) {
    const active = ref(true);
    const blocked = ref(false);
    const scope = scoped
      ? { requestId: "a", active, blocked: computed(() => blocked.value), ready: vi.fn(), close: vi.fn(), draft: vi.fn(),
        preview: async () => ({ revision: 1, side: "closed", mainWidth: 560, mainHeight: 620 }) } as unknown as PopupScope
      : undefined;
    const wrapper = mount(PopupView, {
      props: scope ? { scope } : {},
      attachTo: document.body,
      global: { plugins: [createI18n({ legacy: false, locale: "en", messages: { en } })] },
    });
    wrappers.push(wrapper);
    await flushPromises();
    vi.setSystemTime(Date.now() + 1000);
    return wrapper;
  }

  const calls = (command: string) => mocks.invoke.mock.calls.filter(([name]) => name === command).map(([, args]) => args);
  const submissions = () => calls("submit_popup").map((args) => (args as { submission: { answers: Record<string, unknown>[] } }).submission);
  const boxes = (w: VueWrapper) => w.findAll<HTMLTextAreaElement>("textarea");
  const menu = () => document.body.querySelector<HTMLElement>("[data-testid='todo-mention']");
  const rows = () => [...document.body.querySelectorAll<HTMLElement>(".tm-item")];
  const rowTexts = () => rows().map((row) => row.querySelector(".tm-text")?.textContent);
  const press = (target: EventTarget, init: KeyboardEventInit) => {
    const event = new KeyboardEvent("keydown", { bubbles: true, cancelable: true, ...init });
    target.dispatchEvent(event);
    return event;
  };
  /** The person types `text` at the caret of the box: the field changes and the browser says so. */
  async function type(box: HTMLTextAreaElement, text: string) {
    box.focus();
    const start = box.selectionStart ?? box.value.length;
    box.value = box.value.slice(0, start) + text + box.value.slice(box.selectionEnd ?? start);
    box.setSelectionRange(start + text.length, start + text.length);
    box.dispatchEvent(new InputEvent("input", { bubbles: true, inputType: "insertText", data: text }));
    await flushPromises();
  }
  const link = (id: string, label: string) => `[${label}](askhuman://todo/${id})`;

  it("lists the project's todos when an @ is typed in the box, and narrows them as the word grows", async () => {
    const wrapper = await mountRequest();
    const box = boxes(wrapper)[0].element;
    expect(menu()).toBeNull();

    await type(box, "look at @");
    expect(menu()).not.toBeNull();
    expect(rowTexts()).toEqual(["Add a draft migration test", "Update the release notes"]);
    expect(rows()[0].classList.contains("hover")).toBe(true);
    // The field names the list it is offering.
    expect(box.getAttribute("aria-controls")).toBe(menu()!.id);
    expect(box.getAttribute("aria-activedescendant")).toBe(rows()[0].id);

    await type(box, "REL");
    expect(rowTexts()).toEqual(["Update the release notes"]);

    box.value = "look at ";
    box.setSelectionRange(8, 8);
    box.dispatchEvent(new InputEvent("input", { bubbles: true, inputType: "deleteContentBackward" }));
    await flushPromises();
    expect(menu()).toBeNull();
    expect(box.hasAttribute("aria-controls")).toBe(false);
  });

  it("writes the link of the picked todo into the reply, and the answer that goes out is that text only", async () => {
    const wrapper = await mountRequest();
    const box = boxes(wrapper)[0].element;
    await type(box, "please check @upd");
    expect(rowTexts()).toEqual(["Update the release notes"]);

    const enter = press(box, { key: "Enter" });
    await flushPromises();
    expect(enter.defaultPrevented).toBe(true);
    expect(box.value).toBe(`please check ${link(ID_B, "Update the release notes")} `);
    expect(menu()).toBeNull();
    // Picking sent nothing: no answer, no todo taken.
    expect(submissions()).toEqual([]);
    expect(calls("todos_complete")).toEqual([]);

    await type(box, "first");
    press(box, { key: "Enter", ...PRIMARY });
    await flushPromises();
    const [sent] = submissions();
    expect(sent.answers[0]).toEqual(expect.objectContaining({
      userInput: `please check ${link(ID_B, "Update the release notes")} first`,
    }));
    // A mention is not a dispatch: no todo rides along as the answer, and none is taken off the queue.
    expect(sent.answers[0].todoIds ?? []).toEqual([]);
    expect(calls("todos_complete")).toEqual([]);
    expect(calls("todos_remove")).toEqual([]);
  });

  it("keeps Enter for the list when the popup sends on a bare Enter, and gives it back once the list is gone", async () => {
    overrides = { popupSubmitKey: "enter" };
    const wrapper = await mountRequest();
    const box = boxes(wrapper)[0].element;
    await type(box, "@");

    press(box, { key: "ArrowDown" });
    await flushPromises();
    expect(rows()[1].classList.contains("hover")).toBe(true);
    press(box, { key: "Enter" });
    await flushPromises();
    expect(box.value).toBe(`${link(ID_B, "Update the release notes")} `);
    expect(submissions()).toEqual([]);

    // The list is gone: Enter is the popup's again and sends the answer.
    press(box, { key: "Enter" });
    await flushPromises();
    expect(submissions()).toHaveLength(1);
  });

  it("closes on Esc without closing the popup or leaving the field, and stays closed for that word", async () => {
    const wrapper = await mountRequest();
    const box = boxes(wrapper)[0].element;
    await type(box, "@re");
    expect(menu()).not.toBeNull();

    const esc = press(box, { key: "Escape" });
    await flushPromises();
    expect(esc.defaultPrevented).toBe(true);
    expect(menu()).toBeNull();
    expect(document.activeElement).toBe(box);

    await type(box, "l");
    expect(menu()).toBeNull();
    // Esc was not given to anything else either: the popup is still waiting for its answer.
    expect(submissions()).toEqual([]);
    expect(calls("cancel_popup")).toEqual([]);
  });

  it("leaves a modified Enter to the popup: ⌘/Ctrl+Enter still sends while an @ is being typed", async () => {
    const wrapper = await mountRequest();
    const box = boxes(wrapper)[0].element;
    await type(box, "go @");
    expect(menu()).not.toBeNull();
    press(box, { key: "Enter", ...PRIMARY });
    await flushPromises();
    expect(submissions()).toHaveLength(1);
    expect(submissions()[0].answers[0]).toEqual(expect.objectContaining({ userInput: "go @" }));
  });

  it("opens nothing for an address, a word nothing matches, or a project without todos", async () => {
    const wrapper = await mountRequest();
    const box = boxes(wrapper)[0].element;
    await type(box, "mail me@host");
    expect(menu()).toBeNull();
    await type(box, " then @nothing");
    expect(menu()).toBeNull();
    // Enter is then not the list's: with the default shortcuts it breaks the line (the popup does not send).
    const enter = press(box, { key: "Enter" });
    expect(enter.defaultPrevented).toBe(false);

    store = [];
    wrappers.splice(0).forEach((w) => w.unmount());
    const empty = await mountRequest();
    await type(boxes(empty)[0].element, "@");
    expect(menu()).toBeNull();
  });

  it("leaves what an input method is composing alone, and looks again when the method commits it", async () => {
    const wrapper = await mountRequest();
    const box = boxes(wrapper)[0].element;
    box.focus();
    box.dispatchEvent(new CompositionEvent("compositionstart", { bubbles: true }));
    // The `@` comes out of the method as part of text still being composed: nothing is offered yet.
    box.value = "@";
    box.setSelectionRange(1, 1);
    box.dispatchEvent(new InputEvent("input", { bubbles: true, inputType: "insertCompositionText", isComposing: true, data: "@" }));
    await flushPromises();
    expect(menu()).toBeNull();
    // The keys of the method are its own, even once a menu is up.
    box.dispatchEvent(new CompositionEvent("compositionend", { bubbles: true, data: "@" }));
    await flushPromises();
    expect(rowTexts()).toEqual(["Add a draft migration test", "Update the release notes"]);
    box.dispatchEvent(new CompositionEvent("compositionstart", { bubbles: true }));
    const enter = press(box, { key: "Enter", isComposing: true });
    expect(enter.defaultPrevented).toBe(false);
    expect(box.value).toBe("@");
  });

  it("closes when the field loses the focus, and a click on a row picks it without taking the focus", async () => {
    const wrapper = await mountRequest();
    const box = boxes(wrapper)[0].element;
    await type(box, "@");
    box.blur();
    await flushPromises();
    expect(menu()).toBeNull();

    await type(box, "x");
    box.value = "@";
    box.setSelectionRange(1, 1);
    box.dispatchEvent(new InputEvent("input", { bubbles: true, inputType: "deleteContentBackward" }));
    await flushPromises();
    expect(menu()).not.toBeNull();
    const press1 = new MouseEvent("mousedown", { bubbles: true, cancelable: true });
    rows()[0].dispatchEvent(press1);
    expect(press1.defaultPrevented).toBe(true);
    rows()[0].click();
    await flushPromises();
    expect(box.value).toBe(`${link(ID_A, "Add a draft migration test")} `);
    expect(document.activeElement).toBe(box);
  });

  it("offers the todos in the field of the question that is typed in, one at a time", async () => {
    init = ask("a", 2);
    const wrapper = await mountRequest();
    const [first, second] = boxes(wrapper).map((w) => w.element);
    await type(first, "@");
    expect(menu()).not.toBeNull();
    await type(second, "@u");
    expect(document.body.querySelectorAll("[data-testid='todo-mention']")).toHaveLength(1);
    expect(rowTexts()).toEqual(["Update the release notes"]);
    press(second, { key: "Enter" });
    await flushPromises();
    expect(second.value).toBe(`${link(ID_B, "Update the release notes")} `);
    expect(first.value).toBe("@");
  });
});
