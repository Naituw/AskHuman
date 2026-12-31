import { flushPromises, mount, type VueWrapper } from "@vue/test-utils";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { i18n } from "../../i18n";
import { desktopPlatform } from "../../lib/platform";
import type { HistoryEntry } from "../../lib/types";
import HistoryDetail from "../../components/HistoryDetail.vue";
import HistoryView from "../HistoryView.vue";

const mocks = vi.hoisted(() => {
  let resolvePanel!: () => void;
  const panel = new Promise<void>(resolve => { resolvePanel = resolve; });
  return {
    panel, resolvePanel,
    frame: { side: "right", mainWidth: 600 },
    close: vi.fn(async () => {}),
    read: vi.fn<() => Promise<HistoryEntry[]>>(),
    prepare: vi.fn(async (_scope: string, path: string) => ({ token: path, width: 10, height: 10 })),
    listeners: new Map<string, (event: { payload: unknown }) => void>(),
  };
});
vi.mock("../popup/AttachmentPreviewPanel.vue", async original => {
  await mocks.panel;
  return original();
});
vi.mock("@tauri-apps/api/event", () => ({
  listen: async (name: string, handler: (event: { payload: unknown }) => void) => {
    mocks.listeners.set(name, handler);
    return () => mocks.listeners.delete(name);
  },
}));
vi.mock("@tauri-apps/api/core", () => ({
  convertFileSrc: (token: string, scheme: string) => scheme + "://localhost/" + token,
  invoke: async (command: string, args: Record<string, unknown>) => {
    if (command === "popup_preview_prepare" || command === "popup_preview_layout") {
      if (command === "popup_preview_layout" && !args.open) {
        await mocks.close();
        return { revision: args.version, side: "closed", mainWidth: 900, mainHeight: 620 };
      }
      return { revision: args.version, ...mocks.frame, mainHeight: 620 };
    }
    if (command === "popup_preview_read") {
      return { ...args, content: { kind: "text", text: "Preview" } };
    }
  },
}));
vi.mock("@crabnebula/tauri-plugin-drag", () => ({ startDrag: vi.fn() }));
vi.mock("../../lib/ipc", async () => ({
  historyInit: async () => ({ theme: "light", lang: "en", project: "", projectName: "" }),
  ...(await import("./testHistoryAdapter")).createHistoryAdapter(mocks.read),
  resolveHistorySessionTitles: async () => [],
  resolveHistoryTitleTimelines: async () => [],
  localImageCreateScope: async () => "scope",
  localImagePrepare: mocks.prepare,
  localImageReleaseScope: async () => {},
  localImageReleaseAsset: async () => {},
  fileIconDataUrl: async () => "",
}));

function entry(id: string): HistoryEntry {
  return {
    id, timestampMs: 1000, project: "", source: "", channel: "popup", action: "send", isMarkdown: false,
    message: { text: id, files: [{ name: id + ".txt", path: "/tmp/" + id + ".txt", isImage: false, size: 10 }] },
    questions: [{ message: "Proceed?", predefinedOptions: [] }],
    answers: [{ images: ["/tmp/answer.png"], files: [], selectedOptions: [] }],
  };
}

let view: VueWrapper;
beforeEach(async () => {
  vi.clearAllMocks();
  mocks.frame = { side: "right", mainWidth: 600 };
  vi.stubGlobal("requestAnimationFrame", (callback: FrameRequestCallback) => { callback(0); return 1; });
  mocks.read.mockImplementation(async () => [entry("first"), entry("second")]);
  i18n.global.locale.value = "en";
  view = mount(HistoryView, { attachTo: document.body, global: { plugins: [i18n] } });
  await flushPromises();
});
afterEach(() => {
  view.unmount();
  vi.unstubAllGlobals();
});

it("keeps a selected image mounted across identical and prepended snapshots, but updates a changed path", async () => {
  const selected = () => view.getComponent(HistoryDetail).props("entry");
  const previous = selected();
  const image = view.get(".thumb-preview img").element;
  const refresh = async () => {
    mocks.listeners.get("history-updated")!({ payload: null });
    await flushPromises();
  };
  await refresh();
  expect(selected()).toBe(previous);
  mocks.read.mockResolvedValueOnce([entry("new"), entry("first"), entry("second")]);
  await refresh();
  expect(selected()).toBe(previous);
  expect(view.get(".thumb-preview img").element).toBe(image);
  expect(mocks.prepare).toHaveBeenCalledOnce();

  const changed = entry("first");
  changed.answers[0].images[0] = "/tmp/changed.png";
  mocks.read.mockResolvedValueOnce([changed, entry("second")]);
  await refresh();
  expect(selected()).not.toBe(previous);
  expect(view.get(".thumb-preview img").attributes("src")).toContain("changed.png");
});

async function toggleAttachment() {
  view.get(".attachment").element.dispatchEvent(new MouseEvent("click", { bubbles: true, detail: 1 }));
  await flushPromises();
}

it("keeps native geometry while waiting for the current owner's panel and find input", async () => {
  await toggleAttachment();
  expect(view.get(".attachment").classes()).toContain("selected");
  expect(view.find(".attachment-preview-divider").exists()).toBe(false);
  const geometry = view.get(".history-shell").attributes("style");
  expect(geometry).toContain("--history-main-width: 600px");
  expect(geometry).toContain("grid-template-columns: 600px 6px minmax(0, 1fr)");
  await view.findAll(".entry")[1].trigger("click");
  await flushPromises();
  expect(mocks.close).toHaveBeenCalledOnce();
  await toggleAttachment();
  const mod = desktopPlatform === "mac" ? { metaKey: true } : { ctrlKey: true };
  window.dispatchEvent(new KeyboardEvent("keydown", { key: "f", cancelable: true, ...mod }));
  await flushPromises();
  const input = view.get(".detail-find .popup-find-input").element;
  expect(document.activeElement).toBe(input);
  const option = view.get<HTMLOptionElement>('.popup-find-scope option[value="attachment"]');
  expect(option.element.disabled).toBe(true);
  mocks.resolvePanel();
  await import("../popup/AttachmentPreviewPanel.vue");
  await vi.dynamicImportSettled();
  await flushPromises();
  expect(view.get(".attachment-preview-name").text()).toBe("second.txt");
  expect(view.find(".attachment-preview-divider").exists()).toBe(true);
  expect(view.get(".history-shell").attributes("style")).toBe(geometry);
  expect(document.activeElement).toBe(input);
  expect(option.element.disabled).toBe(false);
  await view.get(".popup-find-scope").setValue("attachment");
  await flushPromises();
  const panel = view.get(".attachment-preview").element;
  const panelInput = view.get(".attachment-preview .popup-find-input").element;
  expect(document.activeElement).toBe(panelInput);

  mocks.read.mockResolvedValueOnce([entry("new"), entry("first"), entry("second")]);
  mocks.listeners.get("history-updated")!({ payload: null });
  await flushPromises();
  expect(view.get(".attachment-preview").element).toBe(panel);
  expect(view.get(".attachment-preview-name").text()).toBe("second.txt");
  expect(document.activeElement).toBe(panelInput);
  expect(mocks.close).toHaveBeenCalledOnce();
});

it("keeps the list collapsed until the native inside preview finishes closing", async () => {
  mocks.frame = { side: "inside", mainWidth: 320 };
  let finish!: () => void;
  mocks.close.mockReturnValueOnce(new Promise<void>(resolve => { finish = resolve; }));
  await toggleAttachment();
  const main = view.get(".history");
  const shell = view.get(".history-shell");
  expect(main.classes()).toContain("list-collapsed");
  await toggleAttachment();
  expect(mocks.close).toHaveBeenCalledOnce();
  expect(view.find(".attachment-preview-divider").exists()).toBe(false);
  expect(main.attributes("style")).toContain("width: 320px");
  expect(main.classes()).toContain("list-collapsed");
  // The layout event can arrive before the resize command returns and releases the frozen frame.
  mocks.listeners.get("history-preview-layout")!({
    payload: { revision: 2, side: "closed", mainWidth: 900, mainHeight: 620 },
  });
  await flushPromises();
  expect(shell.attributes("style")).toContain("--history-main-width: 320px");
  expect(main.classes()).toContain("list-collapsed");
  finish();
  await flushPromises();
  expect(main.classes()).not.toContain("list-collapsed");
  expect(shell.attributes("style")).toContain("--history-main-width: 100vw");
});
