import { flushPromises, mount, type VueWrapper } from "@vue/test-utils";
import { nextTick } from "vue";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { HistoryEntry, HistoryOpenRequest, ProjectInfo } from "../lib/types";

const mocks = vi.hoisted(() => ({
  entries: [] as unknown[],
  projects: [] as unknown[],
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
vi.mock("../lib/ipc", () => ({
  clearAllHistory: vi.fn(async () => 0),
  deleteHistoryEntries: vi.fn(async () => 0),
  getHistory: vi.fn(async () => mocks.entries),
  getHistoryProjects: vi.fn(async () => mocks.projects),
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

const MEMORY_KEY = "askhuman.history.view";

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
const BRAVO_0 = agent("bravo-session-0");
const token = (sessionId: string) => JSON.stringify(["agent", "cursor", sessionId]);

let wrapper: VueWrapper | undefined;
/** Opens the window the way the persistent window's sidebar button creates it: a neutral open. */
async function mountKept() {
  return mountAt("/?historyKeep=1");
}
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
const remembered = () => JSON.parse(localStorage.getItem(MEMORY_KEY) ?? "null");
async function typeQuery(view: VueWrapper, text: string) {
  await view.get(".search-input").setValue(text);
  await settle();
}

describe("history window: a neutral open keeps the last state", () => {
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

  it("opens on everything the first time", async () => {
    const view = await mountKept();
    expect(scopeLabel(view)).toBe(EVERYTHING_LABEL);
    expect(summaries(view)).toEqual(EVERYTHING);
  });

  it("comes back as it was left: scope and keywords", async () => {
    // Scoped to one session by an explicit open (a list row's menu), then narrowed by a keyword.
    const first = await mountAt(`/?historyTarget=${encodeURIComponent(JSON.stringify(ALPHA_0))}`);
    expect(summaries(first)).toEqual(["alpha zeta", "alpha plain"]);
    await typeQuery(first, "plain");
    expect(summaries(first)).toEqual(["alpha plain"]);
    closeWindow();

    const reopened = await mountKept();
    expect(summaries(reopened)).toEqual(["alpha plain"]);
    expect(scopeLabel(reopened)).toContain("alpha-se");
    expect((reopened.get(".search-input").element as HTMLInputElement).value).toBe("plain");
  });

  it("restores a scope the last window was left on after an explicit open, and remembers the tray's open too", async () => {
    // The popup's "history" button: an explicit session. It clears keywords and goes there, as before.
    const first = await mountAt(`/?historyTarget=${encodeURIComponent(JSON.stringify(BRAVO_0))}`);
    expect(summaries(first)).toEqual(["bravo zeta"]);
    closeWindow();
    const second = await mountKept();
    expect(summaries(second)).toEqual(["bravo zeta"]);
    closeWindow();

    // The tray opens on every project; that is the state this window was left in.
    const third = await mountAt("/?all=1");
    expect(summaries(third)).toEqual(EVERYTHING);
    closeWindow();
    const fourth = await mountKept();
    expect(summaries(fourth)).toEqual(EVERYTHING);
  });

  it("restores the attachment conditions too", async () => {
    // Only "alpha plain" carries a Markdown file and only "bravo zeta" an image, so the conditions pick one entry.
    const file = (name: string, isImage: boolean) => ({ path: `/p/${name}`, name, size: 1, isImage });
    mocks.entries = ENTRIES().map((entry) => {
      if (entry.id === "alpha-0b") return { ...entry, message: { ...entry.message, files: [file("plan.md", false)] } };
      if (entry.id === "bravo-0") return { ...entry, message: { ...entry.message, files: [file("shot.png", true)] } };
      return entry;
    });
    localStorage.setItem(
      MEMORY_KEY,
      JSON.stringify({
        project: "__all__",
        session: "__all_history_sessions__",
        query: "",
        attach: { source: "all", withAttachments: true, exts: ["md"] },
      }),
    );
    const view = await mountKept();
    expect(summaries(view)).toEqual(["alpha plain"]);

    // The window holds the conditions as its own state: what it writes next still carries them.
    localStorage.removeItem(MEMORY_KEY);
    await typeQuery(view, "plain");
    expect(remembered()).toMatchObject({ query: "plain", attach: { withAttachments: true, exts: ["md"] } });
  });

  it("still sends an open window to an explicit session and clears its keywords", async () => {
    const view = await mountAt("/?all=1");
    await typeQuery(view, "zeta");
    expect(summaries(view)).toEqual(["bravo zeta", "alpha zeta", "charlie zeta"]);
    await send({ all: false, project: "/p/alpha", target: ALPHA_0 });
    expect(summaries(view)).toEqual(["alpha zeta", "alpha plain"]);
    expect((view.get(".search-input").element as HTMLInputElement).value).toBe("");
  });

  it("falls back to everything for a project or session that is gone, and keeps the keywords", async () => {
    localStorage.setItem(
      MEMORY_KEY,
      JSON.stringify({ project: "/p/alpha", session: token("alpha-session-7"), query: "zeta", attach: {} }),
    );
    const view = await mountKept();
    // The project still has requests; only its vanished session falls back.
    expect(scopeLabel(view)).toContain("alpha");
    expect(scopeLabel(view)).toContain("All sessions");
    expect(summaries(view)).toEqual(["alpha zeta"]);
    closeWindow();

    localStorage.setItem(
      MEMORY_KEY,
      JSON.stringify({ project: "/p/deleted", session: token("deleted-session-0"), query: "zeta", attach: {} }),
    );
    const gone = await mountKept();
    expect(scopeLabel(gone)).toBe(EVERYTHING_LABEL);
    expect(summaries(gone)).toEqual(["bravo zeta", "alpha zeta", "charlie zeta"]);
  });

  it("ignores a memory it cannot read", async () => {
    localStorage.setItem(MEMORY_KEY, "{not json");
    const view = await mountKept();
    expect(scopeLabel(view)).toBe(EVERYTHING_LABEL);
    expect(summaries(view)).toEqual(EVERYTHING);
    // The next change writes a good one over it.
    await typeQuery(view, "plain");
    expect(remembered()).toMatchObject({ project: "__all__", query: "plain" });
  });
});
