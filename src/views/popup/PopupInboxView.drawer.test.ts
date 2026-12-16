import { flushPromises, mount, type VueWrapper } from "@vue/test-utils";
import { createI18n } from "vue-i18n";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import en from "../../i18n/en";
import type { PopupInboxRequest } from "../../lib/types";
import PopupInboxView from "../PopupInboxView.vue";
import type { InboxLayout } from "./usePopupCore";

const mocks = vi.hoisted(() => ({
  invoke: vi.fn(),
  listeners: new Map<string, Set<(event: { payload: unknown }) => void>>(),
}));
vi.mock("@tauri-apps/api/core", () => ({ invoke: mocks.invoke, convertFileSrc: (path: string) => path }));
vi.mock("@tauri-apps/api/event", () => ({ listen: async (name: string, handler: (event: { payload: unknown }) => void) => {
  let listeners = mocks.listeners.get(name);
  if (!listeners) mocks.listeners.set(name, listeners = new Set());
  listeners.add(handler);
  return () => { listeners.delete(handler); };
} }));
vi.mock("@tauri-apps/api/window", () => ({ getCurrentWindow: () => ({ setAlwaysOnTop: vi.fn(), setFocus: vi.fn() }) }));
vi.mock("@tauri-apps/api/webview", () => ({ getCurrentWebview: () => ({ onDragDropEvent: async () => () => {} }) }));
vi.mock("../../lib/platform", async original => ({
  ...(await original<typeof import("../../lib/platform")>()),
  isMac: true, desktopPlatform: "mac", primaryModifierPressed: (e: KeyboardEvent) => e.metaKey,
}));

const ANSWER = 560;
const DRAWER = 400;

function note(id: string, sequence: number): PopupInboxRequest {
  const files = [{ name: `${id}-0.pdf`, path: `/tmp/${id}-0.pdf`, size: 1024, isImage: false }];
  return { requestId: id, sequence, project: "/project", source: "Codex", lang: "en", createdAtMs: sequence,
    agentKind: "codex", agentSessionId: "group",
    interaction: { type: "ask", request: {
      id, isMarkdown: true, async: true, replyMode: "interject", selectOnly: true, single: true, outputFormat: "text",
      message: { text: `Note ${id}`, files }, questions: [{ message: "", predefinedOptions: [{ text: "Received", recommended: false }] }],
    } } };
}
function emit(name: string, payload?: unknown) {
  for (const handler of mocks.listeners.get(name) ?? []) handler({ payload });
}
interface Args { requestId: string; preview: boolean; mainExtent: number; finished: boolean }
const calls = (command: string) => mocks.invoke.mock.calls.filter(([name]) => name === command).map(([, args]) => args as Args);

describe("the preview as a drawer over the persistent window", () => {
  let wrapper: VueWrapper;
  let revision: number;
  let drawer: number;
  /** The window as native lays it out: the answer keeps its column, and a preview that has no room beside it floats. */
  const layout = (preview: boolean, previewWidth = DRAWER): InboxLayout => preview
    ? { revision: ++revision, sidebarWidth: 240, mainWidth: ANSWER, mainHeight: 620, previewWidth, limited: true, overlay: true,
        frame: { width: 806, height: 620 }, canvas: { left: 0, width: 2400, height: 620, frozen: true } }
    : { revision: ++revision, sidebarWidth: 240, mainWidth: ANSWER, mainHeight: 620, previewWidth: 0, limited: false,
        frame: { width: 806, height: 620 }, canvas: { left: 0, width: 2400, height: 620, frozen: true } };
  const shell = () => wrapper.get('.inbox-request[inert="false"] .popup-shell');
  const scrim = () => wrapper.find(".preview-scrim");
  const rootVar = (name: string) => (wrapper.get(".inbox-root").element as HTMLElement).style.getPropertyValue(name);
  async function start() {
    wrapper = mount(PopupInboxView, { attachTo: document.body,
      global: { plugins: [createI18n({ legacy: false, locale: "en", messages: { en } })] } });
    await flushPromises();
    mocks.invoke.mockClear();
  }
  async function open() {
    (shell().get('.attachments .attachment[data-attachment-index="0"]').element as HTMLElement).click();
    await flushPromises();
  }

  beforeEach(() => {
    mocks.listeners.clear();
    revision = 0;
    drawer = DRAWER;
    const requests = [note("n1", 1)];
    vi.stubGlobal("CSS", { escape: (s: string) => s.replace(/[^a-z0-9_-]/gi, c => `\\${c}`) });
    vi.stubGlobal("matchMedia", () => ({ matches: true, addEventListener: vi.fn(), removeEventListener: vi.fn() }));
    vi.stubGlobal("ResizeObserver", class { observe() {} unobserve() {} disconnect() {} });
    vi.stubGlobal("IntersectionObserver", class { observe() {} unobserve() {} disconnect() {} takeRecords() { return []; } });
    mocks.invoke.mockReset();
    mocks.invoke.mockImplementation(async (command: string, args: Args) => {
      switch (command) {
        case "popup_inbox_init": return { recovered: false, presented: true, persistent: true, requests, focusedRequestId: requests[0].requestId };
        case "popup_init": return { theme: "light", alwaysOnTop: false, sourceName: "Codex", project: "/project",
          projectName: "project", language: "en", warm: true, popupSubmitKey: "cmdEnter", interaction: requests[0].interaction };
        case "popup_remote_todos_get": return { id: "proj-1", found: true, rev: 1, name: "project", pending: [] };
        case "popup_inbox_layout": return layout(args.preview, drawer);
        case "popup_inbox_resize_preview": return layout(true, drawer = ANSWER - args.mainExtent);
        case "popup_preview_read": return { ...args, content: { kind: "text", text: "hello" } };
        case "attachments_exist": return [true];
        case "popup_update_state": return { available: false, pending: false };
        case "popup_app_active": return true;
        case "todos_list": return [];
      }
    });
  });

  afterEach(() => {
    wrapper?.unmount();
    vi.restoreAllMocks();
    vi.unstubAllGlobals();
  });

  it("floats over the answer, which keeps its column, and leaves the rest of the window as a scrim", async () => {
    await start();
    expect(scrim().exists()).toBe(false);
    expect(shell().attributes("data-preview-side")).toBe("closed");

    await open();
    expect(shell().attributes("data-preview-side")).toBe("overlay");
    // One column for the answer: the drawer is taken out of the grid and takes its width from the window's allocation.
    expect(shell().element.getAttribute("style")).toContain(`grid-template-columns: ${ANSWER}px;`);
    expect(rootVar("--inbox-preview")).toBe(`${DRAWER}px`);
    expect(rootVar("--inbox-body-width")).toBe(`${ANSWER}px`);
    expect(shell().find(".attachment-preview").exists()).toBe(true);
    expect(shell().find(".attachment-preview-divider").exists()).toBe(true);
    expect(scrim().exists()).toBe(true);
    // The window's own title strip stays a drag handle over the scrim and does not close the drawer.
    expect(wrapper.get(".preview-scrim-drag").attributes("data-tauri-drag-region")).toBeDefined();
  });

  it("closes when the scrim is clicked, the way the drawer's close button closes it", async () => {
    await start();
    await open();
    mocks.invoke.mockClear();
    await scrim().trigger("click");
    await flushPromises();
    expect(calls("popup_inbox_layout").map(call => call.preview)).toEqual([false]);
    expect(shell().find(".attachment-preview").exists()).toBe(false);
    expect(scrim().exists()).toBe(false);
    expect(wrapper.find(".preview-scrim-drag").exists()).toBe(false);
    expect(rootVar("--inbox-preview")).toBe("0px");
  });

  it("does not close when the title strip over the scrim is pressed", async () => {
    await start();
    await open();
    mocks.invoke.mockClear();
    await wrapper.get(".preview-scrim-drag").trigger("click");
    await wrapper.get(".preview-scrim-drag").trigger("pointerdown");
    await flushPromises();
    expect(calls("popup_inbox_layout")).toEqual([]);
    expect(shell().find(".attachment-preview").exists()).toBe(true);
    expect(scrim().exists()).toBe(true);
  });

  it("moves the drawer's left edge, not the answer's width, with the divider's keys", async () => {
    await start();
    await open();
    mocks.invoke.mockClear();
    // The drawer is 400 wide over a 560 answer: its edge is at 160, and one step to the left widens the drawer.
    await shell().get(".attachment-preview-divider").trigger("keydown", { key: "ArrowLeft" });
    await flushPromises();
    expect(calls("popup_inbox_resize_preview")).toEqual([{ requestId: "n1", mainExtent: 140, finished: true }]);
    expect(rootVar("--inbox-preview")).toBe(`${DRAWER + 20}px`);
    expect(shell().element.getAttribute("style")).toContain(`grid-template-columns: ${ANSWER}px;`);
    await shell().get(".attachment-preview-divider").trigger("keydown", { key: "ArrowRight" });
    await flushPromises();
    expect(calls("popup_inbox_resize_preview").map(call => call.mainExtent)).toEqual([140, 160]);
    expect(rootVar("--inbox-preview")).toBe(`${DRAWER}px`);
  });

  it("is a split again, with no scrim, when the window grows to give the preview its own columns", async () => {
    await start();
    await open();
    expect(scrim().exists()).toBe(true);
    emit("popup-inbox-layout", { revision: 99, sidebarWidth: 240, mainWidth: ANSWER, mainHeight: 620, previewWidth: 700,
      limited: false, frame: { width: 1512, height: 620 }, canvas: { left: 0, width: 2400, height: 620, frozen: true } });
    await flushPromises();
    expect(shell().attributes("data-preview-side")).toBe("right");
    expect(shell().element.getAttribute("style")).toContain(`${ANSWER}px 6px 700px`);
    expect(scrim().exists()).toBe(false);
  });

  it("paints over the Sidebar and its divider when it is wider than the answer and reaches across them", async () => {
    // jsdom lays nothing out, so the order is pinned in the source. The drawer sits in the stacking context of the answer's shell,
    // and WebKit gives a size container (the Sidebar) no stacking context of its own, so the z-index of the list head, the
    // avatars and the divider counts in the window's order: the shell has to rank above all of them and must not clip the drawer.
    const { readFileSync } = await vi.importActual<{ readFileSync(path: string, encoding: "utf8"): string }>("node:fs");
    const css = readFileSync("src/views/popup/workspace.css", "utf8");
    const shell = /\.inbox-workspace \.popup-shell\[data-preview-side="overlay"\] \{([^}]*)\}/.exec(css)?.[1] ?? "";
    const divider = /\.inbox-workspace :is\(\.inbox-divider, \.attachment-preview-divider\) \{[^}]*z-index:\s*(\d+)/.exec(css)?.[1];
    expect(shell).toMatch(/overflow:\s*visible/);
    expect(Number(/z-index:\s*(\d+)/.exec(shell)?.[1])).toBeGreaterThan(Number(divider));
  });
});
