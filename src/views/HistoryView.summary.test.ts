import { flushPromises, mount, type VueWrapper } from "@vue/test-utils";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { HistoryEntry } from "../lib/types";
import { PREVIEW_LINE_MAX } from "../lib/previewLine";

const mocks = vi.hoisted(() => ({ entries: [] as HistoryEntry[] }));
vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(async () => undefined),
  convertFileSrc: (token: string, scheme: string) => `${scheme}://localhost/${token}`,
}));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn(async () => () => {}) }));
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
  attachmentsExist: vi.fn(async (paths: string[]) => paths.map(() => true)),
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
    id, timestampMs: 1_700_000_000_000, project: "", source: "", channel: "popup", action: "send", isMarkdown: true,
    message: { text, files: [] }, questions: [], answers: [], ...over,
  };
}

let wrapper: VueWrapper | undefined;
async function summaries() {
  wrapper = mount(HistoryView, { attachTo: document.body, global: { plugins: [i18n] } });
  await flushPromises(); await flushPromises();
  return wrapper.findAll(".entry-summary").map(row => row.text());
}

describe("HistoryView entry summary", () => {
  beforeEach(() => { i18n.global.locale.value = "en"; });
  afterEach(() => { wrapper?.unmount(); wrapper = undefined; document.body.replaceChildren(); });

  it("leads with a short heading and the words under it, not the heading alone", async () => {
    mocks.entries = [entryOf("report", "## Summary\n1. Both checks passed:\n   the build and the tests\n\n---\nNext up: release")];
    expect(await summaries()).toEqual(["Summary 1. Both checks passed: the build and the tests Next up: release"]);
  });

  it("cuts a long report short instead of carrying all of it", async () => {
    const report = ["## Done", ...Array.from({ length: 300 }, (_, i) => `- step ${i} finished and checked`)].join("\n");
    mocks.entries = [entryOf("report", report)];
    const [summary] = await summaries();
    expect(summary.startsWith("Done step 0 finished and checked step 1 finished")).toBe(true);
    expect(summary.endsWith("…")).toBe(true);
    expect(Array.from(summary).length).toBeLessThanOrEqual(PREVIEW_LINE_MAX + 1);
  });

  it("falls back to the first question that says something when the message has no words", async () => {
    mocks.entries = [entryOf("ask", "---", {
      questions: [
        { message: "```\n```", predefinedOptions: [] },
        { message: "**Pick** one", predefinedOptions: [] },
      ],
    })];
    expect(await summaries()).toEqual(["Pick one"]);
  });
});
