import { enableAutoUnmount, flushPromises, mount } from "@vue/test-utils";
import { nextTick, shallowRef } from "vue";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { i18n } from "../i18n";
import { markdownReady } from "../lib/markdown";
import { openPath } from "../lib/ipc";
import { todoHref } from "../lib/todoRefs";
import type { TodoRefState, TodoRefStateEntry } from "../lib/types";
import { AttachmentPanelKey, type AttachmentPanelContext } from "../views/popup/attachmentPanelContext";
import MarkdownContent from "./MarkdownContent.vue";

const refs = vi.hoisted(() => ({
  states: null as unknown as { value: ReadonlyMap<string, TodoRefStateEntry> },
  release: vi.fn(),
  watch: vi.fn(),
}));

vi.mock("../lib/todoRefStates", async () => {
  const { shallowRef: ref } = await import("vue");
  refs.states = ref(new Map());
  refs.watch.mockImplementation(() => refs.release);
  return { todoRefStates: refs.states, watchTodoRefs: refs.watch };
});

vi.mock("../lib/ipc", () => ({
  openPath: vi.fn(async () => {}),
  localImageCreateScope: vi.fn(async () => "scope"),
  localImagePrepare: vi.fn(async () => ({ token: "image", width: 320, height: 180 })),
  localImageReleaseScope: vi.fn(async () => {}),
}));
vi.mock("@tauri-apps/api/core", () => ({
  convertFileSrc: (token: string, scheme: string) => `${scheme}://localhost/${token}`,
}));

enableAutoUnmount(afterEach);

const SOURCE = "Look at [ship the sidebar](askhuman://todo/abc-123) first, then [other](askhuman://todo/def_456).";

function panel(extra: Record<string, unknown> = {}) {
  const activeTodoId = shallowRef<string | null>(null);
  const context = {
    activateTodo: vi.fn(),
    activeTodoId,
    activateLink: vi.fn(),
    showLinkMenu: vi.fn(),
    activeLinkPaths: shallowRef<ReadonlySet<string>>(new Set()),
    ...extra,
  } as unknown as AttachmentPanelContext & { activateTodo: ReturnType<typeof vi.fn> };
  return { context, activeTodoId };
}

async function render(source: string, context?: AttachmentPanelContext) {
  const wrapper = mount(MarkdownContent, {
    props: { source },
    global: { plugins: [i18n], provide: context ? { [AttachmentPanelKey as symbol]: context } : {} },
    attachTo: document.body,
  });
  await flushPromises();
  return wrapper;
}

function state(id: string, value: TodoRefStateEntry["state"]): TodoRefStateEntry {
  return { id, state: value, project: "/project" };
}

describe("MarkdownContent references to todos", () => {
  beforeAll(() => markdownReady);

  beforeEach(() => {
    vi.mocked(openPath).mockClear();
    refs.release.mockClear();
    refs.watch.mockClear();
    refs.states.value = new Map();
    i18n.global.locale.value = "en";
  });

  it("draws a link to a todo as a chip and asks for the state of every todo it names", async () => {
    const { context } = panel();
    const wrapper = await render(SOURCE, context);
    const chips = wrapper.findAll("a.md-todo-ref");
    expect(chips.map((chip) => chip.attributes("data-todo-ref"))).toEqual(["abc-123", "def_456"]);
    // The label is the whole text of the chip: marks and state are drawn by CSS.
    expect(chips[0].text()).toBe("ship the sidebar");
    expect(refs.watch).toHaveBeenLastCalledWith(["abc-123", "def_456"]);
  });

  it("opens the todo in the panel on a click, and never navigates", async () => {
    const { context } = panel();
    const wrapper = await render(SOURCE, context);
    const chip = wrapper.get("a.md-todo-ref");
    const click = new MouseEvent("click", { bubbles: true, cancelable: true, detail: 1 });
    chip.element.dispatchEvent(click);
    expect(click.defaultPrevented).toBe(true);
    expect(context.activateTodo).toHaveBeenCalledExactlyOnceWith("abc-123", chip.element);
    expect(openPath).not.toHaveBeenCalled();

    // The second click of a double click is the same gesture.
    const again = new MouseEvent("click", { bubbles: true, cancelable: true, detail: 2 });
    chip.element.dispatchEvent(again);
    expect(again.defaultPrevented).toBe(true);
    expect(context.activateTodo).toHaveBeenCalledTimes(1);
  });

  it("shows the state of the todo beside the label, and the words for it on hover", async () => {
    const { context } = panel();
    const wrapper = await render(SOURCE, context);
    const [first, second] = wrapper.findAll("a.md-todo-ref");
    expect(first.attributes("data-todo-state")).toBeUndefined();

    refs.states.value = new Map([
      ["abc-123", state("abc-123", "waiting")],
      ["def_456", state("def_456", "gone")],
    ]);
    await nextTick();
    await flushPromises();
    expect(first.attributes("data-todo-state")).toBe("waiting");
    expect(first.attributes("href")).toBe(todoHref("abc-123"));
    expect(first.attributes("data-todo-unavailable")).toBeUndefined();
    expect(first.attributes("title")).toBe("Todo · waiting for your reply");
    expect(second.attributes("data-todo-state")).toBe("gone");
    expect(second.attributes("href")).toBeUndefined();
    expect(second.attributes("data-todo-unavailable")).toBe("");
    expect(second.classes()).toContain("is-unavailable");
    expect(second.attributes("title")).toBe("This todo was not found");
    // A gone todo chip cannot be opened.
    const goneClick = new MouseEvent("click", { bubbles: true, cancelable: true, detail: 1 });
    second.element.dispatchEvent(goneClick);
    expect(context.activateTodo).not.toHaveBeenCalled();
    expect(openPath).not.toHaveBeenCalled();
    // Nothing of it is in the text a copy or a find sees.
    expect(first.text()).toBe("ship the sidebar");

    refs.states.value = new Map([["abc-123", state("abc-123", "done")]]);
    await flushPromises();
    expect(first.attributes("data-todo-state")).toBe("done");
    expect(second.attributes("data-todo-state")).toBeUndefined();
    expect(second.attributes("href")).toBe(todoHref("def_456"));
    expect(second.attributes("data-todo-unavailable")).toBeUndefined();
    expect(second.attributes("title")).toBeUndefined();
  });

  it("words the state in the language of the window", async () => {
    refs.states.value = new Map([["abc-123", state("abc-123", "claimed")]]);
    i18n.global.locale.value = "zh";
    const { context } = panel();
    const wrapper = await render(SOURCE, context);
    expect(wrapper.get("a.md-todo-ref").attributes("title")).toBe("待办 · 进行中");
    i18n.global.locale.value = "en";
    await flushPromises();
    expect(wrapper.get("a.md-todo-ref").attributes("title")).toBe("Todo · in progress");
  });

  it("marks the chip whose todo is open in the panel", async () => {
    const { context, activeTodoId } = panel();
    const wrapper = await render(SOURCE, context);
    const [first, second] = wrapper.findAll("a.md-todo-ref");
    activeTodoId.value = "def_456";
    await flushPromises();
    expect(second.classes()).toContain("is-active");
    expect(second.attributes("aria-current")).toBe("true");
    expect(first.classes()).not.toContain("is-active");
    activeTodoId.value = null;
    await flushPromises();
    expect(second.classes()).not.toContain("is-active");
    expect(second.attributes("aria-current")).toBeUndefined();
  });

  it("draws the state again on the new text when the message changes", async () => {
    refs.states.value = new Map([["abc-123", state("abc-123", "claimed")]]);
    const { context } = panel();
    const wrapper = await render(SOURCE, context);
    await wrapper.setProps({ source: "Now only [that one](askhuman://todo/abc-123)." });
    await flushPromises();
    expect(wrapper.findAll("a.md-todo-ref")).toHaveLength(1);
    expect(wrapper.get("a.md-todo-ref").attributes("data-todo-state")).toBe("claimed");
    expect(refs.watch).toHaveBeenLastCalledWith(["abc-123"]);
    // The earlier watch was let go before the new one began.
    expect(refs.release).toHaveBeenCalled();
  });

  it("lets go of the todos it watched when it goes away", async () => {
    const { context } = panel();
    const wrapper = await render(SOURCE, context);
    refs.release.mockClear();
    wrapper.unmount();
    expect(refs.release).toHaveBeenCalledTimes(1);
  });

  it("draws a non-clickable muted chip where no panel can show the todo", async () => {
    const wrapper = await render(SOURCE);
    const chips = wrapper.findAll("a.md-todo-ref");
    expect(chips).toHaveLength(2);
    expect(chips[0].attributes("href")).toBeUndefined();
    expect(chips[0].attributes("data-todo-unavailable")).toBe("");
    expect(chips[0].classes()).toContain("is-unavailable");
    expect(chips[0].attributes("data-todo-state")).toBeUndefined();
    expect(chips[0].attributes("title")).toBe("Todo (cannot open in this view)");
    expect(refs.watch).not.toHaveBeenCalled();
    const click = new MouseEvent("click", { bubbles: true, cancelable: true });
    chips[0].element.dispatchEvent(click);
    expect(openPath).not.toHaveBeenCalled();
  });

  it("resolves remote popup todo refs against local synced todos and falls back to non-clickable origin state", async () => {
    const remoteTodoRefs = shallowRef<ReadonlyMap<string, TodoRefState>>(new Map([
      ["abc-123", "claimed"],
      ["def_456", "gone"],
    ]));
    refs.states.value = new Map([
      ["abc-123", state("abc-123", "gone")],
      ["def_456", state("def_456", "gone")],
    ]);
    const { context } = panel({ remote: shallowRef(true), remoteTodoRefs });
    const wrapper = await render(
      `${SOURCE} Also [extra](askhuman://todo/ghi-789).`,
      context,
    );
    expect(refs.watch).toHaveBeenLastCalledWith(["abc-123", "def_456", "ghi-789"]);
    const [unsynced, deleted, unknown] = wrapper.findAll("a.md-todo-ref");

    // Exists on origin Mac, not yet synced here: non-clickable chip with origin state ring and reason tooltip.
    expect(unsynced.attributes("href")).toBeUndefined();
    expect(unsynced.attributes("data-todo-unavailable")).toBe("");
    expect(unsynced.classes()).toContain("is-unavailable");
    expect(unsynced.attributes("data-todo-state")).toBe("claimed");
    expect(unsynced.attributes("title")).toBe("Todo · in progress (not synced to this computer)");

    // Deleted on origin Mac too: non-clickable gone chip.
    expect(deleted.attributes("href")).toBeUndefined();
    expect(deleted.attributes("data-todo-unavailable")).toBe("");
    expect(deleted.attributes("data-todo-state")).toBe("gone");
    expect(deleted.attributes("title")).toBe("This todo was not found");

    // Absent from both local store and origin sidecar: non-clickable chip without strikethrough.
    expect(unknown.attributes("href")).toBeUndefined();
    expect(unknown.attributes("data-todo-unavailable")).toBe("");
    expect(unknown.attributes("data-todo-state")).toBeUndefined();
    expect(unknown.attributes("title")).toBe("Todo · not synced to this computer");

    // Clicking any unavailable remote chip does nothing.
    for (const chip of [unsynced, deleted, unknown]) {
      chip.element.dispatchEvent(new MouseEvent("click", { bubbles: true, cancelable: true, detail: 1 }));
    }
    expect(context.activateTodo).not.toHaveBeenCalled();
    expect(openPath).not.toHaveBeenCalled();

    // Once iCloud sync lands locally, the chip upgrades to clickable automatically.
    refs.states.value = new Map([
      ["abc-123", state("abc-123", "waiting")],
      ["def_456", state("def_456", "gone")],
      ["ghi-789", state("ghi-789", "gone")],
    ]);
    await flushPromises();
    expect(unsynced.attributes("href")).toBe(todoHref("abc-123"));
    expect(unsynced.attributes("data-todo-unavailable")).toBeUndefined();
    expect(unsynced.classes()).not.toContain("is-unavailable");
    expect(unsynced.attributes("data-todo-state")).toBe("waiting");
    expect(unsynced.attributes("title")).toBe("Todo · waiting for your reply");

    const click = new MouseEvent("click", { bubbles: true, cancelable: true, detail: 1 });
    unsynced.element.dispatchEvent(click);
    expect(click.defaultPrevented).toBe(true);
    expect(context.activateTodo).toHaveBeenCalledExactlyOnceWith("abc-123", unsynced.element);
  });
});
