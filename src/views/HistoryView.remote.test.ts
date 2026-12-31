// Requests another Mac asked (Mac Multiplex) in the history window: a row that says which Mac asked and how the request
// ended, the words they are found by, and the window opening on the session of a remote popup like on a local one.
import { flushPromises, mount, type VueWrapper } from "@vue/test-utils";
import { nextTick } from "vue";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { HistoryEntry, ProjectInfo } from "../lib/types";

const mocks = vi.hoisted(() => ({
  entries: [] as HistoryEntry[],
  projects: [] as ProjectInfo[],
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
    id, timestampMs: 1_700_000_000_000, project: "/Users/me/app", source: "Claude Code", agentKind: "claude",
    agentSessionId: "own-session", channel: "popup", action: "send", isMarkdown: false,
    message: { text, files: [] }, questions: [], answers: [], ...over,
  };
}

function remoteOf(id: string, text: string, outcome: NonNullable<HistoryEntry["remote"]>["outcome"], over: Partial<HistoryEntry> = {}) {
  const answered = outcome === "answered";
  return entryOf(id, text, {
    project: "mac:studio:/Users/me/app", agentSessionId: "studio-session", channel: answered ? "popup" : "remote",
    action: answered ? "send" : "cancel",
    remote: { hostId: "studio", hostName: "Mac Studio", outcome, by: outcome === "answeredElsewhere" ? "iPhone 15" : null },
    ...over,
  });
}

// Newest first, as the backend returns them.
const ENTRIES = () => [
  entryOf("own", "own question"),
  remoteOf("r-here", "answered here", "answered"),
  remoteOf("r-phone", "answered on the phone", "answeredElsewhere"),
  remoteOf("r-gone", "withdrawn", "cancelled"),
  remoteOf("r-other", "other session", "expired", { agentSessionId: "another-session" }),
].map((entry, index) => ({ ...entry, timestampMs: 1_700_000_000_000 - index * 1000 }));

let wrapper: VueWrapper | undefined;
async function mountHistory(url = "/?all=1") {
  window.history.replaceState({}, "", url);
  wrapper = mount(HistoryView, { attachTo: document.body, global: { plugins: [i18n] } });
  await flushPromises();
  await flushPromises();
  return wrapper;
}
async function settle() {
  await flushPromises();
  await nextTick();
}
const summaries = (view: VueWrapper) => view.findAll(".entry").map((item) => item.find(".entry-summary").text());

describe("history: requests another Mac asked", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    mocks.listeners.clear();
    document.body.replaceChildren();
    i18n.global.locale.value = "en";
    mocks.projects = [
      { key: "/Users/me/app", name: "app", count: 1, lastMs: 1_700_000_000_000 },
      { key: "mac:studio:/Users/me/app", name: "app · Mac Studio", count: 4, lastMs: 1_699_999_999_000 },
    ] satisfies ProjectInfo[];
    mocks.entries = ENTRIES();
  });
  afterEach(() => {
    wrapper?.unmount();
    wrapper = undefined;
    window.history.replaceState({}, "", "/");
  });

  it("lists them with the Mac that asked and how each ended, beside this Mac's own", async () => {
    const view = await mountHistory();
    const rows = view.findAll(".entry");
    expect(rows.map((row) => row.get(".badge").text())).toEqual([
      "Desktop popup", "Answered", "Answered elsewhere", "Cancelled", "Timed out",
    ]);
    expect(rows.map((row) => row.find(".host-badge").exists())).toEqual([false, true, true, true, true]);
    expect(rows[1].get(".host-badge").text()).toBe("Mac Studio");
    expect(rows[1].get(".host-badge").attributes("title")).toBe("Asked on Mac Studio");
    expect(rows[2].get(".badge").classes()).toContain("elsewhere");
    expect(rows[3].get(".badge").classes()).toContain("cancel");
    expect(rows[1].get(".badge").classes()).toContain("send");
    // They sit under the same workspace name as the project of that name on this Mac.
    expect(rows[1].get(".ws-name").text()).toBe("app");
  });

  it("names the Mac in the project picker, so two projects of one name stay apart", async () => {
    const view = await mountHistory();
    await view.get(".scope-btn").trigger("click");
    await settle();
    const projects = view.findAll(".scope-project-label").map((item) => item.text());
    expect(projects).toContain("app (1)");
    expect(projects).toContain("app · Mac Studio (4)");
  });

  it("finds them by the Mac, by how they ended and by who answered", async () => {
    const view = await mountHistory();
    const search = view.get("input.search-input");
    await search.setValue("studio");
    expect(summaries(view)).toEqual(["answered here", "answered on the phone", "withdrawn", "other session"]);
    await search.setValue("iphone");
    expect(summaries(view)).toEqual(["answered on the phone"]);
    await search.setValue("timed out");
    expect(summaries(view)).toEqual(["other session"]);
    await search.setValue("answered elsewhere");
    expect(summaries(view)).toEqual(["answered on the phone"]);
  });

  it("opens on the session of a remote popup once an earlier request of it was kept", async () => {
    const view = await mountHistory("/?project=mac:studio:/Users/me/app&projectName=app");
    // The popup's history button: the asking session of the remote request, narrowed to what was recorded of it.
    mocks.listeners.get("history-open-target")!({
      payload: {
        all: false,
        project: "mac:studio:/Users/me/app",
        target: { type: "agent", agentKind: "claude", sessionId: "studio-session" },
      },
    });
    await settle();
    await settle();
    expect(summaries(view)).toEqual(["answered here", "answered on the phone", "withdrawn"]);
    expect(view.get(".scope-btn-label").text()).toContain("studio-s");
  });

  it("opens on the remote project when nothing was kept of the session yet", async () => {
    const view = await mountHistory("/?all=1");
    mocks.listeners.get("history-open-target")!({
      payload: {
        all: false,
        project: "mac:studio:/Users/me/app",
        target: { type: "agent", agentKind: "claude", sessionId: "a-session-nobody-kept" },
      },
    });
    await settle();
    await settle();
    expect(summaries(view)).toEqual(["answered here", "answered on the phone", "withdrawn", "other session"]);
  });

  it("lists and finds a remote note settled elsewhere with its elsewhere and note badges", async () => {
    mocks.entries = [
      remoteOf("r-note", "Build finished cleanly", "answeredElsewhere", {
        async: true,
        askedAtMs: 1_699_999_900_000,
        questions: [{ message: "", predefinedOptions: [{ text: "Received", recommended: false }] }],
      }),
    ];
    const view = await mountHistory();
    const row = view.get(".entry");
    expect(row.get(".badge").text()).toBe("Answered elsewhere");
    expect(row.get(".badge").classes()).toContain("elsewhere");
    expect(row.get(".badge").classes()).not.toContain("cancel");
    expect(row.get(".host-badge").text()).toBe("Mac Studio");
    expect(row.get(".note-badge").text()).toBe("Note");
    expect(row.get(".entry-summary").text()).toBe("Build finished cleanly");

    const search = view.get("input.search-input");
    for (const term of ["note", "studio", "iphone", "answered elsewhere"]) {
      await search.setValue(term);
      expect(summaries(view)).toEqual(["Build finished cleanly"]);
    }
  });
});
