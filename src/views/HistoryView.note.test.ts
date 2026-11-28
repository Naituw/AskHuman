import { flushPromises, mount, type VueWrapper } from "@vue/test-utils";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { HistoryEntry } from "../lib/types";

const mocks = vi.hoisted(() => ({ entries: [] as unknown[] }));
vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(async () => undefined),
  convertFileSrc: (token: string, scheme: string) => `${scheme}://localhost/${token}`,
}));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn(async () => () => {}) }));
vi.mock("@tauri-apps/api/webviewWindow", () => ({ getCurrentWebviewWindow: () => ({ close: vi.fn(async () => {}) }) }));
vi.mock("@crabnebula/tauri-plugin-drag", () => ({ startDrag: vi.fn(async () => {}) }));
vi.mock("../lib/ipc", () => ({
  clearAllHistory: vi.fn(async () => 0),
  deleteHistoryEntries: vi.fn(async () => 0),
  getHistory: vi.fn(async () => mocks.entries),
  getHistoryProjects: vi.fn(async () => []),
  historyInit: vi.fn(async () => ({ theme: "light", lang: "en", project: "", projectName: "" })),
  resolveHistorySessionTitles: vi.fn(async () => []),
  fileIconDataUrl: vi.fn(async () => ""),
  openPath: vi.fn(async () => {}),
  readImageDataUrl: vi.fn(async () => ""),
  showAttachmentMenu: vi.fn(async () => {}),
  localImageCreateScope: vi.fn(async () => "scope"),
  localImagePrepare: vi.fn(async (_scope: string, path: string) => ({ token: path, width: 10, height: 10 })),
  localImageReleaseAsset: vi.fn(async () => {}),
  localImageReleaseScope: vi.fn(async () => {}),
}));
import HistoryView from "./HistoryView.vue";
import { i18n } from "../i18n";

function entryOf(id: string, text: string, over: Partial<HistoryEntry> = {}): HistoryEntry {
  return {
    id, timestampMs: 1_700_000_000_000, project: "", source: "", channel: "popup", action: "send", isMarkdown: false,
    message: { text, files: [] }, questions: [], answers: [], ...over,
  };
}

let wrapper: VueWrapper | undefined;
async function mountHistory() {
  wrapper = mount(HistoryView, { attachTo: document.body, global: { plugins: [i18n] } });
  await flushPromises(); await flushPromises();
  return wrapper;
}

describe("HistoryView notes", () => {
  beforeEach(() => {
    i18n.global.locale.value = "en";
    mocks.entries = [
      entryOf("note", "Pairing report", {
        async: true,
        noteReply: { delivery: "wake", text: "retry the writes", attachments: [], annotations: [] },
      }),
      entryOf("ask", "Pairing question"),
    ];
  });
  afterEach(() => { wrapper?.unmount(); wrapper = undefined; document.body.replaceChildren(); });

  it("tags a note in the list and leaves an ordinary entry alone", async () => {
    const view = await mountHistory();
    const rows = view.findAll(".entry");
    expect(rows.map(row => row.find(".note-badge").exists())).toEqual([true, false]);
    expect(rows[0].get(".note-badge").text()).toBe("Note");
  });

  it("finds a note by the word for it and by what was written back", async () => {
    const view = await mountHistory();
    const search = view.get("input.search-input");
    await search.setValue("retry");
    await flushPromises();
    expect(view.findAll(".entry").map(row => row.find(".entry-summary").text())).toEqual(["Pairing report"]);
    await search.setValue("note");
    await flushPromises();
    expect(view.findAll(".entry").map(row => row.find(".entry-summary").text())).toEqual(["Pairing report"]);
  });
});
