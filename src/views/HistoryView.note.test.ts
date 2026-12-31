import { flushPromises, mount, type VueWrapper } from "@vue/test-utils";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { HistoryEntry } from "../lib/types";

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
    id, timestampMs: 1_700_000_000_000, project: "", source: "", channel: "popup", action: "send", isMarkdown: false,
    message: { text, files: [] }, questions: [], answers: [], ...over,
  };
}

const awayReport = () => entryOf("away", "Release checks passed", { async: true, awayReport: true });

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
  afterEach(() => { wrapper?.unmount(); wrapper = undefined; document.body.replaceChildren(); vi.unstubAllGlobals(); });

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

  it.each([
    ["en", "Away report", "Note"],
    ["zh", "离开汇报", "留言"],
  ] as const)("shows the report badge only on the away entry in %s", async (locale, reportLabel, noteLabel) => {
    mocks.entries.unshift(awayReport());
    const view = await mountHistory();
    i18n.global.locale.value = locale;
    await view.vm.$nextTick();
    const [report, note, ask] = view.findAll(".entry");
    const reportBadge = report.get(".note-badge");
    expect(reportBadge.text()).toBe(reportLabel);
    expect(reportBadge.attributes("data-away-report")).toBe("true");
    expect(reportBadge.get("svg").attributes("aria-hidden")).toBe("true");
    const noteBadge = note.get(".note-badge");
    expect(noteBadge.text()).toBe(noteLabel);
    expect(noteBadge.attributes("data-away-report")).toBeUndefined();
    expect(noteBadge.find("svg").exists()).toBe(false);
    expect(ask.find(".note-badge").exists()).toBe(false);
  });

  it.each([
    ["en", "Away report", "Note"],
    ["zh", "离开汇报", "留言"],
  ] as const)("finds an away report by the report and note terms in %s", async (locale, reportLabel, noteLabel) => {
    mocks.entries.unshift(awayReport());
    const view = await mountHistory();
    i18n.global.locale.value = locale;
    const search = view.get("input.search-input");
    const summaries = () => view.findAll(".entry-summary").map(row => row.text());
    await search.setValue(reportLabel);
    expect(summaries()).toEqual(["Release checks passed"]);
    await search.setValue(noteLabel);
    expect(summaries()).toEqual(["Release checks passed", "Pairing report"]);
  });

  it("titles an attachment-only note with its first filename", async () => {
    const files = ["proof_v1.md", "details.txt"].map(name => ({ name, path: `/tmp/${name}`, size: 1, isImage: false }));
    mocks.entries = [entryOf("note", "", { async: true, message: { text: "", files },
      questions: [{ message: "", predefinedOptions: [{ text: "Received", recommended: false }] }] })];
    const view = await mountHistory();
    expect(view.get(".entry-summary").text()).toBe("proof_v1.md");
  });

  it.each([
    ["en", "Mobile", "Handled via Mobile"],
    ["zh", "手机", "由 手机 处理"],
  ] as const)("names the mobile channel in the %s list, status and copied entry", async (locale, label, status) => {
    const writeText = vi.fn();
    vi.stubGlobal("navigator", Object.assign(Object.create(navigator), { clipboard: { writeText } }));
    mocks.entries = [entryOf("note", "Pairing report", { async: true, channel: "ios" })];
    const view = await mountHistory();
    i18n.global.locale.value = locale;
    await view.get(".entry").trigger("click");
    expect(view.get(".entry .badge").text()).toBe(label);
    expect(view.get(".status-text").text()).toBe(status);
    await view.get(".status-banner .copy-btn").trigger("click");
    expect(writeText).toHaveBeenCalledWith(expect.stringContaining(status));
  });
});
