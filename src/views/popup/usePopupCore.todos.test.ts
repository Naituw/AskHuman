import { computed, defineComponent, h, ref } from "vue";
import { mount, flushPromises, type VueWrapper } from "@vue/test-utils";
import { createI18n } from "vue-i18n";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import en from "../../i18n/en";
import type { TodoEntry, PopupInit } from "../../lib/types";
const mocks = vi.hoisted(() => ({ invoke: vi.fn(), updated: () => {} }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: mocks.invoke }));
vi.mock("@tauri-apps/api/event", () => ({ listen: async (event: string, handler: () => void) => {
  if (event === "todos-updated") mocks.updated = handler;
  return () => {};
} }));
vi.mock("@tauri-apps/api/window", () => ({ getCurrentWindow: () => ({ setAlwaysOnTop: vi.fn() }) }));
vi.mock("@tauri-apps/api/webview", () => ({ getCurrentWebview: () => ({ onDragDropEvent: async () => () => {} }) }));
vi.mock("@crabnebula/tauri-plugin-drag", () => ({ startDrag: vi.fn() }));
import { usePopupCore, type PopupScope } from "./usePopupCore";


let wrapper: VueWrapper | undefined;
afterEach(() => {
  wrapper?.unmount();
  wrapper = undefined;
  vi.unstubAllGlobals();
  vi.useRealTimers();
  vi.clearAllMocks();
});

async function mountCore(init: PopupInit) {
  vi.stubGlobal("requestAnimationFrame", (f: FrameRequestCallback) => { queueMicrotask(() => f(0)); return 1; });
  vi.stubGlobal("cancelAnimationFrame", vi.fn());
  mocks.invoke.mockImplementation(async (command: string) => {
    if (command === "popup_init") return init;
    if (command === "popup_agent_resolved") return {};
    if (command === "todos_list") return readTodos();
    if (command === "popup_update_state") return { available: false, pending: false };
    return false;
  });
  const scope: PopupScope = {
    requestId: "a", active: ref(true), blocked: computed(() => false), ready: vi.fn(), close: vi.fn(), draft: vi.fn(),
    preview: async () => ({ revision: 1, side: "closed", mainWidth: 560, mainHeight: 620 }),
  };
  const i18n = createI18n({ legacy: false, locale: "en", messages: { en } });
  let ctx!: ReturnType<typeof usePopupCore>;
  wrapper = mount(defineComponent({
    setup() { ctx = usePopupCore(scope); return () => h("div"); },
  }), { global: { plugins: [i18n] } });
  await flushPromises();
  return ctx;
}

function ask(): PopupInit {
  return {
    theme: "light", alwaysOnTop: false, sourceName: "the Loop", project: "/work/SampleApp", projectName: "SampleApp",
    language: "en", warm: true,
    interaction: { type: "ask", request: {
      id: "a", isMarkdown: true, selectOnly: false, single: false, outputFormat: "text",
      message: { text: "", files: [] }, questions: [{ message: "Continue?", predefinedOptions: [] }],
    } },
  };
}

const original = { id: "t", text: "Review", createdAtMs: 1 };
const renamed = { ...original, text: "Revised" };
const readTodos = vi.fn<() => Promise<TodoEntry[]>>();
beforeEach(() => {
  readTodos.mockReset().mockResolvedValue([original]);
});

describe("live project todos", () => {
  it("keeps the newest read when an older refresh finishes last", async () => {
    const ctx = await mountCore(ask());
    let older!: (rows: TodoEntry[]) => void;
    let newer!: (rows: TodoEntry[]) => void;
    readTodos.mockImplementationOnce(() => new Promise(resolve => { older = resolve; }))
      .mockImplementationOnce(() => new Promise(resolve => { newer = resolve; }));
    mocks.updated();
    mocks.updated();
    newer([renamed]);
    await flushPromises();
    expect(ctx.todos.value).toEqual([renamed]);
    older([original]);
    await flushPromises();
    expect(ctx.todos.value).toEqual([renamed]);
  });

  it("drops the selected chip when its todo disappears externally", async () => {
    const ctx = await mountCore(ask());
    ctx.toggleTodo("t");
    expect(ctx.todoChosenIds.value).toEqual(["t"]);
    readTodos.mockResolvedValue([]);
    mocks.updated();
    await flushPromises();
    expect(ctx.todoChosenIds.value).toEqual([]);
  });

  it("shows a rename but sends the text frozen when the chip was picked", async () => {
    const ctx = await mountCore(ask());
    ctx.toggleTodo("t");
    readTodos.mockResolvedValue([renamed]);
    mocks.updated();
    await flushPromises();
    expect(ctx.todos.value).toEqual([renamed]);
    expect(ctx.todoChosenIds.value).toEqual(["t"]);
    await ctx.submit();
    expect(mocks.invoke).toHaveBeenCalledWith("submit_popup", expect.objectContaining({
      submission: expect.objectContaining({ answers: [expect.objectContaining({
        todoIds: ["t"], userInput: "Please work on [Review](askhuman://todo/t).",
      })] }),
    }));
  });

  it("cancels the claim expiry callback on unmount", async () => {
    vi.useFakeTimers({ toFake: ["Date", "setTimeout", "clearTimeout", "setInterval", "clearInterval"] });
    readTodos.mockResolvedValue([{ ...original, claim: { agentKind: "codex", leaseUntilMs: Date.now() + 5000 } }]);
    const ctx = await mountCore(ask());
    expect(ctx.todoClaims.value.get("t")).toBe("codex");
    wrapper!.unmount();
    wrapper = undefined;
    vi.advanceTimersByTime(5001);
    expect(ctx.todoClaims.value.get("t")).toBe("codex");
  });
});
