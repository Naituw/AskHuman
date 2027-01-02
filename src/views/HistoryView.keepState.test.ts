import { flushPromises, mount, type VueWrapper } from "@vue/test-utils";
import { nextTick } from "vue";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { HistoryEntry, HistoryOpenRequest, ProjectInfo } from "../lib/types";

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

const LEGACY_MEMORY_KEY = "askhuman.history.view";

function entryOf(id: string, name: string, session: number, text: string): HistoryEntry {
  return {
    id,
    timestampMs: 0,
    project: `/p/${name}`,
    source: "",
    agentKind: "cursor",
    agentSessionId: `${name}-session-${session}`,
    mcpInstanceId: null,
    channel: "popup",
    action: "send",
    isMarkdown: false,
    message: { text, files: [] },
    questions: [],
    answers: [],
  };
}

// Newest first, as the backend returns them.
const ENTRIES = () =>
  [
    entryOf("bravo-0", "bravo", 0, "bravo zeta"),
    entryOf("alpha-0a", "alpha", 0, "alpha zeta"),
    entryOf("alpha-0b", "alpha", 0, "alpha plain"),
    entryOf("charlie-0", "charlie", 0, "charlie zeta"),
    entryOf("alpha-1", "alpha", 1, "alpha other"),
  ].map((entry, index) => ({ ...entry, timestampMs: 1_700_000_000_000 - index * 1000 }));

const EVERYTHING = ["bravo zeta", "alpha zeta", "alpha plain", "charlie zeta", "alpha other"];
const EVERYTHING_LABEL = "All projects · All sessions";

const agent = (sessionId: string) => ({ type: "agent" as const, agentKind: "cursor", sessionId });
const ALPHA_0 = agent("alpha-session-0");

let wrapper: VueWrapper | undefined;
async function mountAt(url: string) {
  window.history.replaceState({}, "", url);
  wrapper = mount(HistoryView, { attachTo: document.body, global: { plugins: [i18n] } });
  await flushPromises();
  await flushPromises();
  return wrapper;
}
function closeWindow() {
  wrapper?.unmount();
  wrapper = undefined;
}
async function settle() {
  await flushPromises();
  await nextTick();
}
async function send(request: HistoryOpenRequest) {
  mocks.listeners.get("history-open-target")!({ payload: request });
  await settle();
  await settle();
}

const summaries = (view: VueWrapper) => view.findAll(".entry").map((item) => item.find(".entry-summary").text());
const scopeLabel = (view: VueWrapper) => view.get(".scope-btn-label").text();
async function typeQuery(view: VueWrapper, text: string) {
  await view.get(".search-input").setValue(text);
  await settle();
}

describe("history window: neutral fresh open starts clean without cross-close memory", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    mocks.listeners.clear();
    localStorage.clear();
    document.body.replaceChildren();
    i18n.global.locale.value = "en";
    mocks.projects = ["alpha", "bravo", "charlie"].map<ProjectInfo>((name, i) => ({
      key: `/p/${name}`,
      name,
      count: name === "alpha" ? 3 : 1,
      lastMs: 1_700_000_000_000 - i,
    }));
    mocks.entries = ENTRIES();
  });
  afterEach(() => {
    wrapper?.unmount();
    wrapper = undefined;
    window.history.replaceState({}, "", "/");
  });

  it("opens on everything on a neutral open and never writes legacy view memory", async () => {
    const view = await mountAt("/?all=1");
    expect(scopeLabel(view)).toBe(EVERYTHING_LABEL);
    expect(summaries(view)).toEqual(EVERYTHING);
    await typeQuery(view, "plain");
    expect(summaries(view)).toEqual(["alpha plain"]);
    expect(localStorage.getItem(LEGACY_MEMORY_KEY)).toBeNull();
  });

  it("does not carry a targeted session or search across closing and reopening neutrally", async () => {
    // Opened from a message's History button and narrowed with a keyword, then closed.
    const first = await mountAt(`/?historyTarget=${encodeURIComponent(JSON.stringify(ALPHA_0))}`);
    expect(summaries(first)).toEqual(["alpha zeta", "alpha plain"]);
    await typeQuery(first, "plain");
    expect(summaries(first)).toEqual(["alpha plain"]);
    closeWindow();

    // Next neutral open (sidebar, tray, or Window menu) lands fresh on All projects · All sessions.
    const reopened = await mountAt("/?all=1");
    expect(scopeLabel(reopened)).toBe(EVERYTHING_LABEL);
    expect(summaries(reopened)).toEqual(EVERYTHING);
    expect((reopened.get(".search-input").element as HTMLInputElement).value).toBe("");
    closeWindow();

    // Legacy `historyKeep=1` URLs also open clean on everything.
    const legacy = await mountAt("/?historyKeep=1");
    expect(scopeLabel(legacy)).toBe(EVERYTHING_LABEL);
    expect(summaries(legacy)).toEqual(EVERYTHING);
  });

  it("ignores stale legacy localStorage memory left by an older version", async () => {
    localStorage.setItem(
      LEGACY_MEMORY_KEY,
      JSON.stringify({
        project: "/p/alpha",
        session: JSON.stringify(["agent", "cursor", "alpha-session-0"]),
        query: "plain",
        attach: { source: "all", withAttachments: true, exts: ["md"] },
      }),
    );
    const view = await mountAt("/?historyKeep=1");
    expect(scopeLabel(view)).toBe(EVERYTHING_LABEL);
    expect(summaries(view)).toEqual(EVERYTHING);
    expect((view.get(".search-input").element as HTMLInputElement).value).toBe("");
  });

  it("still sends an open window to an explicit session and clears its keywords", async () => {
    const view = await mountAt("/?all=1");
    await typeQuery(view, "zeta");
    expect(summaries(view)).toEqual(["bravo zeta", "alpha zeta", "charlie zeta"]);
    await send({ all: false, project: "/p/alpha", target: ALPHA_0 });
    expect(summaries(view)).toEqual(["alpha zeta", "alpha plain"]);
    expect((view.get(".search-input").element as HTMLInputElement).value).toBe("");
  });
});
