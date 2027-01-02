// The marks of sessions on the History rows (docs/specs/session-marks.md §6): the chip on the avatar of a request and the label
// at the end of its footer line. A request another Mac asked shows the mark that Mac last sent for its session.
import { flushPromises, mount, type VueWrapper } from "@vue/test-utils";
import { nextTick } from "vue";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { HistoryEntry, ProjectInfo } from "../lib/types";
import { resetSessionMarksForTest } from "../lib/sessionMarkStore";

const mocks = vi.hoisted(() => ({
  entries: [] as HistoryEntry[],
  projects: [] as ProjectInfo[],
  marks: {} as Record<string, unknown>,
  remoteMarks: {} as Record<string, Record<string, unknown>>,
  listeners: new Map<string, (event: { payload: unknown }) => void>(),
}));
vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(async () => undefined),
  convertFileSrc: (token: string, scheme: string) => `${scheme}://localhost/${token}`,
}));
vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(async (name: string, handler: (event: { payload: unknown }) => void) => {
    mocks.listeners.set(name, handler);
    return () => {
      mocks.listeners.delete(name);
    };
  }),
}));
vi.mock("@tauri-apps/api/webviewWindow", () => ({ getCurrentWebviewWindow: () => ({ close: vi.fn(async () => {}) }) }));
vi.mock("@crabnebula/tauri-plugin-drag", () => ({ startDrag: vi.fn(async () => {}) }));
vi.mock("../lib/ipc", async () => ({
  clearAllHistory: vi.fn(async () => 0),
  deleteHistoryEntries: vi.fn(async () => 0),
  ...(await import("./history/testHistoryAdapter")).createHistoryAdapter(() => mocks.entries, () => mocks.projects),
  historyInit: vi.fn(async () => ({ theme: "light", lang: "en", project: "/work/HumanInLoop", projectName: "HumanInLoop" })),
  resolveHistorySessionTitles: vi.fn(async () => []),
  resolveHistoryTitleTimelines: vi.fn(async () => []),
  searchSessionTitles: vi.fn(async () => []),
  sessionMarksLoad: vi.fn(async () => mocks.marks),
  sessionMarksRemoteLoad: vi.fn(async () => mocks.remoteMarks),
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

function entry(over: Partial<HistoryEntry> & { id: string }): HistoryEntry {
  return {
    timestampMs: 1_700_000_000_000,
    project: "/work/HumanInLoop",
    source: "Codex",
    agentKind: "codex",
    agentSessionId: "session-1",
    mcpInstanceId: null,
    channel: "popup",
    action: "send",
    isMarkdown: false,
    message: { text: "Question body", files: [] },
    questions: [{ message: "Proceed?", predefinedOptions: [] }],
    answers: [{ selectedOptions: [], userInput: "Yes", images: [], files: [] }],
    ...over,
  };
}

describe("HistoryView with session marks", () => {
  let wrapper: VueWrapper | undefined;
  beforeEach(() => {
    vi.clearAllMocks();
    mocks.listeners.clear();
    mocks.projects = [{ key: "/work/HumanInLoop", name: "HumanInLoop", count: 3, lastMs: 200 }] as ProjectInfo[];
    mocks.marks = { "codex:session-1": { glyph: "F", color: "blue", label: "前端", updatedAtMs: 1 } };
    mocks.remoteMarks = {};
    mocks.entries = [];
    resetSessionMarksForTest();
    i18n.global.locale.value = "en";
  });
  afterEach(() => {
    wrapper?.unmount();
    wrapper = undefined;
    document.body.innerHTML = "";
  });
  async function mountHistory() {
    wrapper = mount(HistoryView, { attachTo: document.body, global: { plugins: [i18n] } });
    await flushPromises();
    await flushPromises();
    await nextTick();
    return wrapper;
  }

  it("puts the chip of the session's mark on each of its requests and the label after the workspace", async () => {
    mocks.entries = [
      entry({ id: "marked", timestampMs: 300 }),
      entry({ id: "plain", timestampMs: 200, agentSessionId: "session-2" }),
    ];
    const view = await mountHistory();
    const [marked, plain] = view.findAll(".entry");
    expect(marked.get(".session-mark-chip").text()).toBe("F\uFE0E");
    expect(marked.get(".entry-workspace .mark-pill").text()).toBe("前端");
    expect(plain.find(".session-mark-chip").exists()).toBe(false);
    expect(plain.find(".mark-pill").exists()).toBe(false);
  });

  const fromStudio = { hostId: "studio", hostName: "Mac Studio", outcome: "answered", by: null } as HistoryEntry["remote"];

  it("leaves a request another Mac asked unmarked until that Mac marks its session, whatever the id is here", async () => {
    mocks.entries = [entry({ id: "remote", remote: fromStudio })];
    const view = await mountHistory();
    expect(view.find(".entry .session-mark-chip").exists()).toBe(false);
    expect(view.find(".entry .mark-pill").exists()).toBe(false);
  });

  it("shows the mark that Mac sent on the requests it asked, and this Mac's own mark on its own", async () => {
    mocks.remoteMarks = { studio: { "codex:session-1": { glyph: "S", color: "green", label: "Studio", updatedAtMs: 2 } } };
    mocks.entries = [
      entry({ id: "remote", timestampMs: 300, remote: fromStudio }),
      entry({ id: "mine", timestampMs: 200 }),
    ];
    const view = await mountHistory();
    const [remote, mine] = view.findAll(".entry");
    expect(remote.get(".session-mark-chip").text()).toBe("S\uFE0E");
    expect(remote.get(".entry-workspace .mark-pill").text()).toBe("Studio");
    expect(mine.get(".session-mark-chip").text()).toBe("F\uFE0E");
    expect(mine.get(".entry-workspace .mark-pill").text()).toBe("前端");
  });
});
