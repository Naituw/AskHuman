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
  panelImport: undefined as Promise<void> | undefined,
}));
vi.mock("./AttachmentPreviewPanel.vue", async original => {
  await mocks.panelImport;
  return original<typeof import("./AttachmentPreviewPanel.vue")>();
});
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
  const files = [0, 1].map(index => ({ name: `${id}-${index}.pdf`, path: `/tmp/${id}-${index}.pdf`, size: 1024, isImage: false }));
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
interface Args { requestId: string; preview: boolean; mainExtent: number; finished: boolean; avoidInWindowPreview?: boolean }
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
  const scrim = () => wrapper.find(".attachment-preview-scrim");
  const strip = () => wrapper.find(".attachment-preview-scrim-drag");
  const rootVar = (name: string) => (wrapper.get(".inbox-root").element as HTMLElement).style.getPropertyValue(name);
  async function start() {
    wrapper = mount(PopupInboxView, { attachTo: document.body,
      global: { plugins: [createI18n({ legacy: false, locale: "en", messages: { en } })] } });
    await flushPromises();
    mocks.invoke.mockClear();
  }
  async function open() {
    (shell().get('.attachments .attachment[data-attachment-index="0"]').element as HTMLElement).click();
    await vi.dynamicImportSettled();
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
        case "attachments_exist": return [true, true];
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

  it("floats over the answer as a card, which keeps its column, and leaves the rest of the window as a scrim", async () => {
    await start();
    expect(scrim().exists()).toBe(false);
    expect(shell().attributes("data-preview-side")).toBe("closed");

    let release!: () => void;
    mocks.panelImport = new Promise<void>(resolve => { release = resolve; });
    (shell().get('.attachments .attachment[data-attachment-index="0"]').element as HTMLElement).click();
    await flushPromises();
    try {
      expect(shell().attributes("data-preview-side")).toBe("closed");
      expect(calls("popup_inbox_layout").some(call => call.preview)).toBe(false);
      expect(scrim().exists()).toBe(false);
      expect(shell().find(".attachment-preview").exists()).toBe(false);
    } finally {
      release();
    }
    await import("./AttachmentPreviewPanel.vue");
    await flushPromises();
    expect(shell().attributes("data-preview-side")).toBe("overlay");
    // One column for the answer: the drawer is taken out of the grid and takes its width from the window's allocation.
    expect(shell().element.getAttribute("style")).toContain(`grid-template-columns: ${ANSWER}px;`);
    expect(rootVar("--inbox-preview")).toBe(`${DRAWER}px`);
    expect(rootVar("--inbox-body-width")).toBe(`${ANSWER}px`);
    expect(shell().find(".attachment-preview").exists()).toBe(true);
    expect(shell().find(".attachment-preview-divider").exists()).toBe(true);
    // The card is `--drawer-width` wide, which is what the window allocated; it and its scrim are the shell's own children, so the
    // scrim can lie between the answer and the card.
    expect(shell().get(".attachment-preview").classes()).toContain("drawer");
    expect(shell().get(".attachment-preview").element.getAttribute("style")).toContain(`--drawer-width: ${DRAWER}px`);
    expect(shell().find(".attachment-preview-scrim").exists()).toBe(true);
    expect(scrim().exists()).toBe(true);
    // The window's own title strip stays a drag handle over the scrim and does not close the drawer.
    expect(strip().attributes("data-tauri-drag-region")).toBeDefined();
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
    expect(strip().exists()).toBe(false);
    expect(rootVar("--inbox-preview")).toBe("0px");
  });

  it("does not close when the title strip over the scrim is pressed", async () => {
    await start();
    await open();
    mocks.invoke.mockClear();
    await strip().trigger("click");
    await strip().trigger("pointerdown");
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

  describe("the list of attachments behind the file name", () => {
    const picker = () => shell().get(".attachment-preview-picker");
    const items = () => [...document.body.querySelectorAll<HTMLElement>(".attachment-picker [role=menuitemradio]")];
    const press = (target: Element, type: string) => target.dispatchEvent(new MouseEvent(type, { bubbles: true, cancelable: true }));
    afterEach(() => { document.body.querySelectorAll(".inbox-row-menu").forEach(node => node.remove()); });

    it("is the answer's own list, which the scrim hides, and shows another file on a pick", async () => {
      await start();
      await open();
      expect(picker().text()).toBe("n1-0.pdf");
      await picker().trigger("click");
      await flushPromises();
      expect(items().map(item => item.querySelector(".att-name")?.textContent)).toEqual(["n1-0.pdf", "n1-1.pdf"]);
      expect(items().map(item => item.getAttribute("aria-checked"))).toEqual(["true", "false"]);
      mocks.invoke.mockClear();
      items()[1].click();
      await flushPromises();
      expect(document.body.querySelector(".attachment-picker")).toBeNull();
      expect(shell().get(".attachment-preview-name").text()).toBe("n1-1.pdf");
      expect(calls("popup_preview_read")).toEqual([expect.objectContaining({ requestId: "n1", index: 1 })]);
      // Only the file changed: the drawer stays as it was.
      expect(shell().attributes("data-preview-side")).toBe("overlay");
      expect(calls("popup_inbox_layout").map(call => call.preview)).not.toContain(false);
    });

    it("is dismissed by the scrim without closing the drawer: the press that ends it is the list's, then the scrim is the scrim again", async () => {
      await start();
      await open();
      await picker().trigger("click");
      await flushPromises();
      expect(items()).toHaveLength(2);
      mocks.invoke.mockClear();
      press(scrim().element, "pointerdown");
      press(scrim().element, "pointerup");
      await scrim().trigger("click");
      await flushPromises();
      expect(document.body.querySelector(".attachment-picker")).toBeNull();
      expect(shell().find(".attachment-preview").exists()).toBe(true);
      expect(calls("popup_inbox_layout")).toEqual([]);
      // The next press on the scrim closes the drawer, as it did before the list.
      await new Promise(resolve => setTimeout(resolve, 0));
      await scrim().trigger("click");
      await flushPromises();
      expect(calls("popup_inbox_layout").map(call => call.preview)).toEqual([false]);
      expect(shell().find(".attachment-preview").exists()).toBe(false);
    });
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
    expect(shell().get(".attachment-preview").classes()).not.toContain("drawer");
    expect(shell().get(".attachment-preview").element.getAttribute("style") ?? "").not.toContain("--drawer-width");
  });

  it("paints over the Sidebar and its divider when it is wider than the answer and reaches across them", async () => {
    // jsdom lays nothing out, so the order is pinned in the source. The drawer sits in the stacking context of the answer's shell,
    // and WebKit gives a size container (the Sidebar) no stacking context of its own, so the z-index of the list head, the
    // avatars and the divider counts in the window's order: the shell has to rank above all of them and must not clip the drawer.
    const { readFileSync } = await vi.importActual<{ readFileSync(path: string, encoding: "utf8"): string }>("node:fs");
    const css = readFileSync("src/views/popup/workspace.css", "utf8");
    // Keyed on the card and its scrim, which outlive the layout that made them while they leave.
    const shell = /\.inbox-workspace \.popup-shell:has\(> :is\(\.attachment-preview\.drawer, \.attachment-preview-scrim\)\) \{([^}]*)\}/.exec(css)?.[1] ?? "";
    const divider = /\.inbox-workspace :is\(\.inbox-divider, \.attachment-preview-divider\) \{[^}]*z-index:\s*(\d+)/.exec(css)?.[1];
    expect(shell).toMatch(/overflow:\s*visible/);
    expect(Number(/z-index:\s*(\d+)/.exec(shell)?.[1])).toBeGreaterThan(Number(divider));
  });

  it("stacks the answer, the scrim, the title strip, the card and the card's divider in that order inside the shell", async () => {
    const { readFileSync } = await vi.importActual<{ readFileSync(path: string, encoding: "utf8"): string }>("node:fs");
    const css = readFileSync("src/views/popup/workspace.css", "utf8");
    const level = (selector: string) => {
      const rule = new RegExp(`${selector.replace(/[.[\]()>+*?^$|\\]/g, "\\$&")} \\{([^}]*)\\}`).exec(css)?.[1] ?? "";
      return Number(/z-index:\s*(\d+)/.exec(rule)?.[1]);
    };
    const scrim = level(".inbox-workspace .popup-shell > .attachment-preview-scrim");
    const strip = level(".macos .inbox-workspace .popup-shell > .attachment-preview-scrim-drag");
    const card = level(".inbox-workspace .popup-shell > .attachment-preview.drawer");
    const grip = level('.inbox-workspace .popup-shell[data-preview-side="overlay"] > .attachment-preview-divider');
    expect([scrim, strip, card, grip].every(Number.isFinite)).toBe(true);
    expect(scrim).toBeLessThan(strip);
    expect(strip).toBeLessThan(card);
    expect(card).toBeLessThan(grip);
  });

  it("paints no hairline on the card's divider, which the card's own border and rounded corners make unnecessary", async () => {
    // The hairline between two columns is a straight line down the divider's whole height, and the divider spans the card's. On the
    // card it ran on past the rounded corners, and it stood at the card's final place while the card was still sliding in.
    const { readFileSync } = await vi.importActual<{ readFileSync(path: string, encoding: "utf8"): string }>("node:fs");
    const css = readFileSync("src/views/popup/workspace.css", "utf8");
    const rule = /\.inbox-workspace \.popup-shell\[data-preview-side="overlay"\] > \.attachment-preview-divider \{([^}]*)\}/.exec(css)?.[1] ?? "";
    expect(rule).toMatch(/position:\s*absolute/);
    expect(rule).toMatch(/box-shadow:\s*none/);
  });

  it("dims the window with the dark scrim in the dark theme, chosen or brought by the system, and with the light one otherwise", async () => {
    // `applyTheme` gives a chosen theme a class on the root and leaves "follow the system" to `prefers-color-scheme`, which gets no
    // class. A dark rule keyed on `.theme-dark` alone therefore never reached a window that follows a dark system, which kept the
    // light scrim over its near-black surface, and the card hardly stood out from what was behind it.
    const { readFileSync } = await vi.importActual<{ readFileSync(path: string, encoding: "utf8"): string }>("node:fs");
    const css = readFileSync("src/views/popup/workspace.css", "utf8");
    const colour = "(#[0-9a-f]{6,8})";
    const light = new RegExp(`^\\.inbox-workspace \\{ --drawer-scrim:${colour}; \\}`, "m").exec(css)?.[1];
    const chosen = new RegExp(`^\\.theme-dark \\.inbox-workspace \\{ --drawer-scrim:${colour}; \\}`, "m").exec(css)?.[1];
    // Not for a window that chose the light theme while the system is dark: the media rule leaves that class out.
    const system = new RegExp(
      `@media \\(prefers-color-scheme: dark\\) \\{\\s*:root:not\\(\\.theme-light\\) \\.inbox-workspace \\{ --drawer-scrim:${colour}; \\}`,
    ).exec(css)?.[1];
    expect(light).toBeDefined();
    expect(chosen).toBeDefined();
    expect(chosen).not.toBe(light);
    expect(system).toBe(chosen);
    // The scrim itself paints what the theme chose, and no rule keyed on the class alone paints it a colour of its own.
    const scrim = /\.inbox-workspace \.popup-shell > \.attachment-preview-scrim \{([^}]*)\}/.exec(css)?.[1] ?? "";
    expect(scrim).toMatch(/background:\s*var\(--drawer-scrim\)/);
    expect(css).not.toMatch(/\.theme-dark[^{]*\.attachment-preview-scrim\s*\{/);
  });

  describe("switching messages when the target's preview would open in-window (D150)", () => {
    let items: PopupInboxRequest[];
    let fitMode: "beside" | "inWindow";
    let layoutIntercept: ((args: Args) => InboxLayout | Promise<InboxLayout> | undefined) | null;
    const besideLayout = (preview: boolean): InboxLayout => preview
      ? { revision: ++revision, sidebarWidth: 240, mainWidth: ANSWER, mainHeight: 620, previewWidth: 700, limited: false, overlay: false,
          frame: { width: 1512, height: 620 }, canvas: { left: 0, width: 2400, height: 620, frozen: true } }
      : layout(false);
    const activeAttachment = (index = 0) => shell().get(`.attachments .attachment[data-attachment-index="${index}"]`);
    const noteInSession = (id: string, sequence: number, session: string): PopupInboxRequest => {
      const req = note(id, sequence);
      return { ...req, agentSessionId: session };
    };
    async function startMulti(persistent = true) {
      layoutIntercept = null;
      fitMode = "beside";
      items = [noteInSession("a1", 1, "sess-a"), noteInSession("b1", 2, "sess-b")];
      mocks.invoke.mockReset();
      mocks.invoke.mockImplementation(async (command: string, args: Args) => {
        switch (command) {
          case "popup_inbox_init": return { recovered: false, presented: true, persistent, requests: items, focusedRequestId: items[0].requestId };
          case "popup_init": {
            const req = items.find(r => r.requestId === args.requestId) ?? items[0];
            return { theme: "light", alwaysOnTop: false, sourceName: "Codex", project: "/project",
              projectName: "project", language: "en", warm: true, popupSubmitKey: "cmdEnter", interaction: req.interaction };
          }
          case "popup_remote_todos_get": return { id: "proj-1", found: true, rev: 1, name: "project", pending: [] };
          case "popup_inbox_layout": {
            const custom = layoutIntercept?.(args);
            if (custom !== undefined) return custom;
            if (!args.preview) return layout(false);
            if (fitMode === "inWindow") {
              return args.avoidInWindowPreview ? layout(false) : layout(true, drawer);
            }
            return besideLayout(true);
          }
          case "popup_inbox_resize_preview": return layout(true, drawer = ANSWER - args.mainExtent);
          case "popup_preview_read": return { ...args, content: { kind: "text", text: `body-${args.requestId}` } };
          case "attachments_exist": return [true, true];
          case "popup_update_state": return { available: false, pending: false };
          case "popup_app_active": return true;
          case "todos_list": return [];
        }
      });
      wrapper = mount(PopupInboxView, { attachTo: document.body,
        global: { plugins: [createI18n({ legacy: false, locale: "en", messages: { en } })] } });
      await flushPromises();
      mocks.invoke.mockClear();
    }

    it("closes the target's remembered preview on switch when native declines an in-window restore, while manual open still works and keeps cache", async () => {
      await startMulti(true);
      // Open a1's preview while beside-the-window space is available, then switch to b1 (no preview).
      await open();
      expect(shell().attributes("data-preview-side")).toBe("right");
      expect(calls("popup_preview_read")).toHaveLength(1);
      await wrapper.get('[data-inbox-row="b1"]').trigger("click");
      await flushPromises();
      expect(shell().find(".attachment-preview").exists()).toBe(false);

      // Move to a position where opening a preview would float in-window, then switch back to a1.
      fitMode = "inWindow";
      mocks.invoke.mockClear();
      await wrapper.get('[data-inbox-row="a1"]').trigger("click");
      await flushPromises();
      expect(calls("popup_inbox_layout")).toEqual([expect.objectContaining({ preview: true, avoidInWindowPreview: true })]);
      expect(shell().find(".attachment-preview").exists()).toBe(false);
      expect(scrim().exists()).toBe(false);
      expect(activeAttachment(0).classes()).not.toContain("selected");

      // A subsequent manual click on the attachment still opens in-window and reuses the cached content.
      mocks.invoke.mockClear();
      await open();
      expect(calls("popup_inbox_layout")).toEqual([expect.objectContaining({ preview: true })]);
      expect(calls("popup_inbox_layout")[0].avoidInWindowPreview).toBeUndefined();
      expect(shell().attributes("data-preview-side")).toBe("overlay");
      expect(scrim().exists()).toBe(true);
      expect(calls("popup_preview_read")).toHaveLength(0);
    });

    it("holds the incoming preview while switching away from an overlay so no drawer flashes before native declines it", async () => {
      await startMulti(true);
      // Open b1's preview earlier, then return to a1 and open a1's preview as an in-window drawer.
      await wrapper.get('[data-inbox-row="b1"]').trigger("click");
      await flushPromises();
      await open();
      await wrapper.get('[data-inbox-row="a1"]').trigger("click");
      await flushPromises();
      fitMode = "inWindow";
      await open();
      expect(shell().attributes("data-preview-side")).toBe("overlay");
      expect(scrim().exists()).toBe(true);

      // Pause popup_inbox_layout mid-switch from a1 (overlay) to b1 (remembered preview) via remote completion.
      let releaseLayout!: (value: InboxLayout) => void;
      layoutIntercept = () => new Promise<InboxLayout>(resolve => { releaseLayout = resolve; });
      mocks.invoke.mockClear();
      emit("popup-inbox-terminal", { requestId: "a1", winner: "remote" });
      await flushPromises();
      expect(calls("popup_inbox_layout")).toEqual([expect.objectContaining({ preview: true, avoidInWindowPreview: true })]);
      // While layout is pending, b1 must not mount a drawer or scrim from a1's stale overlay allocation.
      expect(wrapper.get('[data-inbox-request="b1"] .popup-shell').find(".attachment-preview").exists()).toBe(false);
      expect(wrapper.get('[data-inbox-request="b1"] .popup-shell').find(".attachment-preview-scrim").exists()).toBe(false);

      releaseLayout(layout(false));
      await flushPromises();
      expect(shell().find(".attachment-preview").exists()).toBe(false);
      expect(scrim().exists()).toBe(false);
      expect(activeAttachment(0).classes()).not.toContain("selected");
    });

    it("restores the target's preview side-by-side when switching from an overlay after room becomes available", async () => {
      await startMulti(true);
      await wrapper.get('[data-inbox-row="b1"]').trigger("click");
      await flushPromises();
      await open();
      await wrapper.get('[data-inbox-row="a1"]').trigger("click");
      await flushPromises();
      fitMode = "inWindow";
      await open();
      expect(shell().attributes("data-preview-side")).toBe("overlay");

      // Window moved into open space: native allows side-by-side restore on switch to b1.
      fitMode = "beside";
      mocks.invoke.mockClear();
      emit("popup-inbox-focus", "b1");
      await flushPromises();
      expect(calls("popup_inbox_layout")).toEqual([expect.objectContaining({ preview: true, avoidInWindowPreview: true })]);
      expect(shell().attributes("data-preview-side")).toBe("right");
      expect(shell().find(".attachment-preview").exists()).toBe(true);
      expect(scrim().exists()).toBe(false);
    });

    it("suppresses non-file panel previews such as expanded inline blocks on message switch too", async () => {
      await startMulti(true);
      wrapper.unmount();
      items = [
        {
          ...noteInSession("a1", 1, "sess-a"),
          interaction: { type: "ask", request: {
            id: "a1", isMarkdown: true, async: true, replyMode: "interject", selectOnly: true, single: true, outputFormat: "text",
            message: { text: "```ts\nconst answer = 42;\n```", files: [] },
            questions: [{ message: "", predefinedOptions: [{ text: "Received", recommended: false }] }],
          } },
        },
        noteInSession("b1", 2, "sess-b"),
      ];
      wrapper = mount(PopupInboxView, { attachTo: document.body,
        global: { plugins: [createI18n({ legacy: false, locale: "en", messages: { en } })] } });
      await flushPromises();
      await shell().get(".code-block .blk-expand").trigger("click");
      await flushPromises();
      expect(shell().attributes("data-preview-side")).toBe("right");

      await wrapper.get('[data-inbox-row="b1"]').trigger("click");
      await flushPromises();
      fitMode = "inWindow";
      mocks.invoke.mockClear();
      await wrapper.get('[data-inbox-row="a1"]').trigger("click");
      await flushPromises();
      expect(calls("popup_inbox_layout")).toEqual([expect.objectContaining({ preview: true, avoidInWindowPreview: true })]);
      expect(shell().find(".attachment-preview").exists()).toBe(false);
      expect(scrim().exists()).toBe(false);
      // Clicking the expand button manually still opens the block as an in-window drawer.
      mocks.invoke.mockClear();
      await shell().get(".code-block .blk-expand").trigger("click");
      await flushPromises();
      expect(calls("popup_inbox_layout")[0].avoidInWindowPreview).toBeUndefined();
      expect(shell().attributes("data-preview-side")).toBe("overlay");
    });

    it("does not pass avoidInWindowPreview on reconcile or in classic (non-persistent) popup mode", async () => {
      await startMulti(true);
      fitMode = "inWindow";
      await open();
      mocks.invoke.mockClear();
      emit("popup-inbox-reconcile");
      await flushPromises();
      expect(calls("popup_inbox_layout")).toHaveLength(1);
      expect(calls("popup_inbox_layout")[0].avoidInWindowPreview).toBeUndefined();
      expect(shell().attributes("data-preview-side")).toBe("overlay");

      wrapper.unmount();
      await startMulti(false);
      await open();
      await wrapper.get('[data-inbox-row="b1"]').trigger("click");
      await flushPromises();
      fitMode = "inWindow";
      mocks.invoke.mockClear();
      await wrapper.get('[data-inbox-row="a1"]').trigger("click");
      await flushPromises();
      expect(calls("popup_inbox_layout")[0].avoidInWindowPreview).toBeUndefined();
    });

    it("attempts responsive canvas reuse without freezing when switching between two side-by-side previews", async () => {
      await startMulti(true);
      const nativeBeside = (preview: boolean): InboxLayout => ({
        ...besideLayout(preview),
        canvas: { left: 246, width: preview ? 1132 : 806, height: 620, frozen: false },
      });
      layoutIntercept = args => nativeBeside(!!args.preview);
      await open();
      await wrapper.get('[data-inbox-row="b1"]').trigger("click");
      await flushPromises();
      await open();
      expect(shell().attributes("data-preview-side")).toBe("right");
      expect(wrapper.classes()).not.toContain("inbox-frozen");

      mocks.invoke.mockClear();
      let sawFrozenDuringLayout = false;
      layoutIntercept = args => {
        sawFrozenDuringLayout = wrapper.classes().includes("inbox-frozen");
        return nativeBeside(!!args.preview);
      };
      await wrapper.get('[data-inbox-row="a1"]').trigger("click");
      await flushPromises();
      expect(sawFrozenDuringLayout).toBe(false);
      expect(calls("popup_inbox_layout")).toEqual([
        expect.objectContaining({ preview: true, avoidInWindowPreview: true, reuseOnly: true }),
      ]);
      expect(shell().attributes("data-preview-side")).toBe("right");
    });
  });
});
