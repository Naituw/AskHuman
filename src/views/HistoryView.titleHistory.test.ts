import { flushPromises, mount, type VueWrapper } from "@vue/test-utils";
import { nextTick } from "vue";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type {
  HistoryEntry,
  HistorySessionTitleRequest,
  ProjectInfo,
  SessionTitlePeriod,
  SessionTitleSearchHit,
} from "../lib/types";

const mocks = vi.hoisted(() => ({
  entries: [] as HistoryEntry[],
  projects: [] as ProjectInfo[],
  listeners: new Map<string, (event: { payload: unknown }) => void>(),
  titles: {} as Record<string, string>,
  timelines: {} as Record<string, unknown[]>,
  hits: [] as unknown[],
  search: vi.fn(),
  timelinesFor: vi.fn(),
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
  resolveHistorySessionTitles: vi.fn(async (requests: HistorySessionTitleRequest[]) =>
    requests.filter((r) => mocks.titles[r.sessionId]).map((r) => ({ token: r.token, title: mocks.titles[r.sessionId] })),
  ),
  resolveHistoryTitleTimelines: mocks.timelinesFor,
  searchSessionTitles: mocks.search,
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

// Searching History by the titles a session once had (docs/specs/session-title-sync.md §7.3).

function entry(id: string, sessionId: string, timestampMs: number, text: string): HistoryEntry {
  return {
    id,
    timestampMs,
    project: "/p/alpha",
    source: "",
    agentKind: "codex",
    agentSessionId: sessionId,
    mcpInstanceId: null,
    channel: "popup",
    action: "send",
    isMarkdown: false,
    message: { text, files: [] },
    questions: [],
    answers: [],
  };
}

function period(title: string, fromMs: number, toMs: number | null): SessionTitlePeriod {
  return { title, src: "agent", fromMs, toMs };
}

function hit(sessionId: string, matched: string, current: string, project = "/p/alpha"): SessionTitleSearchHit {
  return {
    agentKind: "codex",
    sessionId,
    project,
    currentTitle: current,
    lastActiveMs: Date.now() - 3_600_000,
    titleCount: 2,
    matches: [period(matched, 100, 200)],
  };
}

let wrapper: VueWrapper | undefined;
async function mountHistory() {
  window.history.replaceState({}, "", "/?all=1");
  wrapper = mount(HistoryView, { attachTo: document.body, global: { plugins: [i18n] } });
  await flushPromises();
  await flushPromises();
  return wrapper;
}
async function settle() {
  await flushPromises();
  await nextTick();
}
async function typeQuery(view: VueWrapper, text: string) {
  await view.get(".search-input").setValue(text);
  await settle();
}

const rows = (view: VueWrapper) => view.findAll(".entry:not(.session-row)");
const summaries = (view: VueWrapper) => rows(view).map((row) => row.get(".entry-summary").text());
const sessionRows = (view: VueWrapper) => view.findAll("[data-testid=history-session-row]");

describe("History search through the titles a session had", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    mocks.listeners.clear();
    document.body.replaceChildren();
    i18n.global.locale.value = "en";
    mocks.projects = [{ key: "/p/alpha", name: "alpha", count: 3, lastMs: 300 } satisfies ProjectInfo];
    // s1 was "Hopper analysis" until 200 and "Ship it" since; s2 only ever had one title. Newest first.
    mocks.entries = [
      entry("e3", "s2", 300, "Unrelated question"),
      entry("e2", "s1", 250, "Second question"),
      entry("e1", "s1", 150, "First question"),
    ];
    mocks.titles = { s1: "Ship it", s2: "Docs polish" };
    mocks.timelines = {
      s1: [period("Hopper analysis", 100, 200), period("Ship it", 200, null)],
      s2: [period("Docs polish", 0, null)],
    };
    mocks.hits = [];
    mocks.timelinesFor.mockImplementation(async (requests: HistorySessionTitleRequest[]) =>
      requests.filter((r) => mocks.timelines[r.sessionId]).map((r) => ({ token: r.token, periods: mocks.timelines[r.sessionId] })),
    );
    mocks.search.mockImplementation(async () => mocks.hits);
  });
  afterEach(() => {
    wrapper?.unmount();
    wrapper = undefined;
    window.history.replaceState({}, "", "/");
  });

  it("finds a request by a title its session has since lost and marks it as a former name", async () => {
    const view = await mountHistory();
    await typeQuery(view, "hopper");
    expect(summaries(view)).toEqual(["First question"]);
    const row = rows(view)[0];
    expect(row.get("[data-testid=history-alias-badge]").text()).toBe("Former name");
    expect(row.get(".ws-title").text()).toBe("Hopper analysis");
    expect(row.get(".ws-title mark").text()).toBe("Hopper");
  });

  it("says that the session's other requests fell under other titles, and shows them all on request", async () => {
    const view = await mountHistory();
    await typeQuery(view, "hopper");
    const note = view.get("[data-testid=history-other-periods]");
    expect(note.text()).toContain("1 more request of this session was sent under other titles (now “Ship it”)");
    await note.get("button").trigger("click");
    await settle();
    expect((view.get(".search-input").element as HTMLInputElement).value).toBe("");
    expect(summaries(view)).toEqual(["Second question", "First question"]);
    expect(view.find("[data-testid=history-other-periods]").exists()).toBe(false);
  });

  it("marks nothing for requests the session's current title finds", async () => {
    const view = await mountHistory();
    await typeQuery(view, "ship");
    expect(summaries(view)).toEqual(["Second question", "First question"]);
    expect(view.find("[data-testid=history-alias-badge]").exists()).toBe(false);
    expect(view.find("[data-testid=history-other-periods]").exists()).toBe(false);
  });

  it("finds nothing extra without the title history, as before", async () => {
    mocks.timelines = {};
    const view = await mountHistory();
    await typeQuery(view, "hopper");
    expect(rows(view)).toHaveLength(0);
  });

  it("lists sessions that had a matching title but have no request among the results", async () => {
    mocks.hits = [hit("s9", "Hopper experiments", "Cleanup"), hit("s2", "Hopper docs", "Docs polish")];
    const view = await mountHistory();
    await typeQuery(view, "hopper");
    await vi.waitFor(() => expect(sessionRows(view)).toHaveLength(2));
    expect(mocks.search).toHaveBeenLastCalledWith("hopper");

    const [never, asked] = sessionRows(view);
    expect(never.get(".alias-badge").text()).toBe("Former name");
    expect(never.get(".entry-summary mark").text()).toBe("Hopper");
    expect(never.text()).toContain("Now “Cleanup”");
    expect(never.text()).toContain("No requests on record");
    expect(never.find("button").exists()).toBe(false);

    expect(asked.text()).toContain("View 1 request");
    await asked.get("button").trigger("click");
    await settle();
    expect(summaries(view)).toEqual(["Unrelated question"]);
    expect(sessionRows(view)).toHaveLength(0);
  });

  it("looks up nothing for an empty search and drops the rows when it is cleared", async () => {
    mocks.hits = [hit("s9", "Hopper experiments", "Cleanup")];
    const view = await mountHistory();
    expect(mocks.search).not.toHaveBeenCalled();
    await typeQuery(view, "hopper");
    await vi.waitFor(() => expect(sessionRows(view)).toHaveLength(1));
    await typeQuery(view, "");
    expect(sessionRows(view)).toHaveLength(0);
  });

  it("keeps the session rows to the project the window is on", async () => {
    mocks.hits = [hit("s9", "Hopper experiments", "Cleanup", "/p/other"), hit("s8", "Hopper notes", "Notes", "/p/alpha")];
    const view = await mountHistory();
    mocks.listeners.get("history-open-target")!({ payload: { all: false, project: "/p/alpha", target: null } });
    await settle();
    await settle();
    await typeQuery(view, "hopper");
    await vi.waitFor(() => expect(sessionRows(view).length).toBeGreaterThan(0));
    expect(sessionRows(view).map((row) => row.text())).toEqual([expect.stringContaining("Hopper notes")]);
  });

  it("opens onto the stretch of one title and says so in a tag that takes it away", async () => {
    const view = await mountHistory();
    mocks.listeners.get("history-open-target")!({
      payload: { all: true, project: "", target: { type: "agent", agentKind: "codex", sessionId: "s1", fromMs: 100, toMs: 200 } },
    });
    await settle();
    await settle();
    expect(summaries(view)).toEqual(["First question"]);
    const chip = view.get("[data-testid=history-period-chip]");
    expect(chip.text()).toContain("Hopper analysis");
    await chip.get("button").trigger("click");
    await settle();
    expect(view.find("[data-testid=history-period-chip]").exists()).toBe(false);
    expect(summaries(view)).toEqual(["Second question", "First question"]);
  });

  it("opens onto the current title's stretch with no end", async () => {
    const view = await mountHistory();
    mocks.listeners.get("history-open-target")!({
      payload: { all: true, project: "", target: { type: "agent", agentKind: "codex", sessionId: "s1", fromMs: 200 } },
    });
    await settle();
    await settle();
    expect(summaries(view)).toEqual(["Second question"]);
    expect(view.get("[data-testid=history-period-chip]").text()).toContain("now");
  });

  it("drops the period when another scope is chosen", async () => {
    const view = await mountHistory();
    mocks.listeners.get("history-open-target")!({
      payload: { all: true, project: "", target: { type: "agent", agentKind: "codex", sessionId: "s1", fromMs: 100, toMs: 200 } },
    });
    await settle();
    await settle();
    expect(view.find("[data-testid=history-period-chip]").exists()).toBe(true);
    mocks.listeners.get("history-open-target")!({ payload: { all: true, project: "", target: null } });
    await settle();
    await settle();
    expect(view.find("[data-testid=history-period-chip]").exists()).toBe(false);
    expect(summaries(view)).toEqual(["Unrelated question", "Second question", "First question"]);
  });

  it("tells in the scope menu how many former names a session has", async () => {
    const view = await mountHistory();
    await view.get(".scope-btn").trigger("click");
    await settle();
    const titles = view.findAll(".scope-session-menu button").map((button) => button.attributes("title") ?? "");
    expect(titles.some((title) => title.includes("Ship it") && title.includes("1 former name"))).toBe(true);
    expect(titles.find((title) => title.includes("Docs polish"))).not.toContain("former name");
  });
});
