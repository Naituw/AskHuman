import { flushPromises, mount, type VueWrapper } from "@vue/test-utils";
import { nextTick } from "vue";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { i18n } from "../../i18n";
import type { HistoryEntry, HistoryEntryResponse, HistorySearchResponse, SessionTitleSearchHit } from "../../lib/types";
import { historyEntry, historyList, historySearch } from "../../lib/ipc";
import HistoryListRow from "./HistoryListRow.vue";
import * as previews from "../../lib/previewLine";
import * as markStore from "../../lib/sessionMarkStore";
import * as historyRows from "./historyRows";
import HistoryView from "../HistoryView.vue";

const mocks = vi.hoisted(() => ({
  read: vi.fn<() => Promise<HistoryEntry[]>>(),
  listeners: new Map<string, (event: { payload: unknown }) => void>(),
  init: vi.fn(async () => ({ theme: "light", lang: "en", project: "", projectName: "" })),
  titles: vi.fn(async () => []),
  timelines: vi.fn(async () => []),
  search: vi.fn<(query: string) => Promise<SessionTitleSearchHit[]>>(),
  marks: vi.fn(async () => ({})),
  remoteMarks: vi.fn(async () => ({})),
  remove: vi.fn(async (_ids: string[]) => 0),
}));
vi.mock("@tauri-apps/api/event", () => ({
  listen: async (name: string, handler: (event: { payload: unknown }) => void) => {
    mocks.listeners.set(name, handler);
    return () => mocks.listeners.delete(name);
  },
}));
vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn(async () => undefined), convertFileSrc: vi.fn() }));
vi.mock("@crabnebula/tauri-plugin-drag", () => ({ startDrag: vi.fn() }));
vi.mock("../../lib/ipc", async () => {
  const { createHistoryAdapter } = await import("./testHistoryAdapter");
  const history = createHistoryAdapter(mocks.read, undefined, entry => "Report " + entry.id);
  return {
    historyInit: mocks.init,
    historyList: vi.fn(history.historyList),
    historySearch: vi.fn(history.historySearch),
    historyEntry: vi.fn(history.historyEntry),
    resolveHistorySessionTitles: mocks.titles,
    resolveHistoryTitleTimelines: mocks.timelines,
    searchSessionTitles: mocks.search,
    sessionMarksLoad: mocks.marks,
    sessionMarksRemoteLoad: mocks.remoteMarks,
    deleteHistoryEntries: mocks.remove,
    localImageReleaseScope: vi.fn(),
  };
});
vi.mock("../../components/HistoryDetail.vue", () => ({
  default: { props: ["entry"], template: '<div class="detail-id">{{ entry.id }}</div>' },
}));

function entry(i: number): HistoryEntry {
  return {
    id: String(i), project: "/work/SampleApp", source: "Codex", agentKind: "codex",
    agentSessionId: String(i % 50), channel: "popup", action: "send", isMarkdown: true,
    timestampMs: 1_700_000_000_000 - i * 1000,
    message: { text: "## Report " + i + "\n" + "- **Complete** [checks](file) with results\n".repeat(78), files: [] },
    questions: [], answers: [],
  };
}

function deferred<T>() {
  let resolve!: (result: T) => void;
  const promise = new Promise<T>(done => { resolve = done; });
  return { promise, resolve };
}

let view: VueWrapper;
function render(updates?: string[]) {
  view = mount(HistoryView, {
    attachTo: document.body,
    global: {
      plugins: [i18n],
      mixins: [{
        updated() {
          const { row } = this.$props as { row?: historyRows.HistoryRow };
          if (row) updates?.push(row.entry.id);
        },
      }],
    },
  });
}

function emit(name: string, payload?: unknown) {
  mocks.listeners.get(name)!({ payload });
}

beforeEach(() => {
  vi.clearAllMocks();
  mocks.search.mockResolvedValue([]);
  window.history.replaceState({}, "", "/?all=1");
  i18n.global.locale.value = "en";
});
afterEach(() => {
  view.unmount();
  vi.useRealTimers();
  vi.restoreAllMocks();
  window.history.replaceState({}, "", "/");
});

it("limits mounts and selection work for 2,000 projected records", async () => {
  const entries = Array.from({ length: 2000 }, (_, i) => entry(i));
  mocks.read.mockResolvedValue(entries);
  const preview = vi.spyOn(previews, "previewLine");
  const OriginalFormatter = Intl.DateTimeFormat;
  const format = vi.spyOn(Intl, "DateTimeFormat").mockImplementation(function (locale, options) {
    return new OriginalFormatter(locale, options);
  });
  vi.spyOn(Element.prototype, "clientHeight", "get").mockReturnValue(640);
  const time = vi.spyOn(historyRows, "relativeTime");
  const updates: string[] = [];
  const start = performance.now();
  render(updates);
  await flushPromises();
  await nextTick();
  const initial = performance.now() - start;
  const rows = view.findAll(".entry");
  expect(rows.length).toBeGreaterThanOrEqual(8);
  expect(rows.length).toBeLessThanOrEqual(20);
  expect(preview).not.toHaveBeenCalled();
  expect(historyList).toHaveBeenCalledOnce();
  expect(historyEntry).toHaveBeenCalledOnce();
  expect(format).toHaveBeenCalledTimes(1);
  expect(time).toHaveBeenCalledTimes(rows.length);
  time.mockClear();
  updates.length = 0;
  preview.mockClear();
  format.mockClear();
  const clicks = [];
  for (let i = 1; i <= 5; i++) {
    const before = performance.now();
    await rows[i].trigger("click");
    clicks.push(performance.now() - before);
    expect(updates.splice(0)).toEqual([String(i - 1), String(i)]);
  }
  await flushPromises();
  console.log({ initialMs: initial, mounted: rows.length, clickMs: clicks });
  expect(view.get(".detail-id").text()).toBe("5");
  expect(preview).not.toHaveBeenCalled();
  expect(format).not.toHaveBeenCalled();
  expect(time).not.toHaveBeenCalled();
  expect(view.get(".entry-list").element.scrollTop).toBe(0);

  await view.get(".entry-list").trigger("keydown", { key: "End" });
  await nextTick();
  expect(view.get(".entry.active").text()).toContain("Report 1999");
  expect(view.get(".entry-list").element.scrollTop).toBeGreaterThan(100_000);
  await view.get(".entry-list").trigger("keydown", { key: "ArrowUp" });
  await flushPromises();
  expect(view.get(".detail-id").text()).toBe("1998");
  await view.get(".search-input").setValue("1999 complete");
  expect(view.findAll(".entry")).toHaveLength(1);
  expect(view.get(".entry-summary mark").text()).toBe("1999");
  expect(preview).not.toHaveBeenCalled();
});

it("subscribes to marks once, without reading the store again as rows enter the window", async () => {
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
  const subscribe = vi.spyOn(markStore, "watchSessionMarks");
  mocks.read.mockResolvedValueOnce(Array.from({ length: 100 }, (_, i) => entry(i)));
  render();
  await flushPromises();
  await vi.advanceTimersByTimeAsync(1);
  const list = view.get(".entry-list");
  for (const top of [3500, 7000, 0]) {
    list.element.scrollTop = top;
    await list.trigger("scroll");
    await vi.advanceTimersByTimeAsync(1);
  }
  expect(subscribe).toHaveBeenCalledOnce();
  expect(mocks.marks).toHaveBeenCalledOnce();
  expect(mocks.remoteMarks).toHaveBeenCalledOnce();
});

it("never shows an empty result before the initial response, including a truly empty history", async () => {
  const initial = deferred<HistoryEntry[]>();
  mocks.read.mockReturnValueOnce(initial.promise);
  render();
  expect(view.find(".empty").exists()).toBe(false);
  expect(view.get("[aria-busy=true]").text()).toBe("Loading…");
  await flushPromises();
  expect(view.find(".empty").exists()).toBe(false);
  expect(view.find(".select-hint").exists()).toBe(false);
  initial.resolve([]);
  await flushPromises();
  expect(view.find("[aria-busy=true]").exists()).toBe(false);
  expect(view.find(".empty").exists()).toBe(true);
});

it("keeps the list, detail and scroll anchor through a pending refresh and a prepended record", async () => {
  const records = Array.from({ length: 100 }, (_, i) => entry(i));
  const refreshed = deferred<HistoryEntry[]>();
  mocks.read.mockResolvedValueOnce(records).mockReturnValueOnce(refreshed.promise);
  render();
  await flushPromises();
  const list = view.get(".entry-list");
  list.element.scrollTop = 6 + 50 * 84 + 14;
  await list.trigger("scroll");
  const selectedRow = () => view.findAllComponents(HistoryListRow).find(row => row.props("active"))!.props("row");
  await view.findAll(".entry")[10].trigger("click");
  await flushPromises();
  const detail = view.get(".detail-id");
  const row = selectedRow();
  const revalidation = deferred<HistoryEntryResponse>();
  vi.mocked(historyEntry).mockReturnValueOnce(revalidation.promise);
  expect(detail.text()).toBe("50");
  emit("history-updated");
  await flushPromises();
  expect(list.element.scrollTop).toBe(4220);
  expect(view.get(".detail-id").element).toBe(detail.element);
  expect(view.find(".history-loading").exists()).toBe(false);
  expect(view.find(".empty").exists()).toBe(false);
  const preview = vi.spyOn(previews, "previewLine");
  refreshed.resolve([entry(100), ...records.map(e => ({ ...e }))]);
  await flushPromises();
  expect(preview).not.toHaveBeenCalled();
  expect(selectedRow()).toBe(row);
  expect(historyEntry).toHaveBeenCalledTimes(3);
  expect(view.get(".detail-id").element).toBe(detail.element);
  const [revision, id] = vi.mocked(historyEntry).mock.calls[2];
  expect(id).toBe("50");
  revalidation.resolve({ revision, stale: false, entry: entry(50) });
  await flushPromises();
  expect(list.element.scrollTop).toBe(4304);
  expect(view.get(".entry-list").element).toBe(list.element);
  expect(view.get(".detail-id").element).toBe(detail.element);
  expect(detail.text()).toBe("50");
  expect(view.get(".entry.active").text()).toContain("Report 50");
});

it("keeps a search typed while the first snapshot is in flight", async () => {
  const first = deferred<HistoryEntry[]>();
  mocks.read.mockReturnValueOnce(first.promise);
  render();
  await flushPromises();
  expect(mocks.read).toHaveBeenCalledOnce();
  const input = view.get<HTMLInputElement>(".search-input");
  await input.setValue("report 51");
  first.resolve([entry(0), entry(51)]);
  await flushPromises();
  expect(historySearch).toHaveBeenCalledWith(expect.any(String), ["report", "51"]);
  expect(input.element.value).toBe("report 51");
  expect(view.findAll(".entry")).toHaveLength(1);
  expect(view.get(".detail-id").text()).toBe("51");
});

it.each([
  { edit: null, expected: "Away auto-reply", ids: ["1"] },
  { edit: "report 0", expected: "report 0", ids: ["0"] },
  { edit: "", expected: "", ids: ["1", "0"] },
])("publishes a channel link with its snapshot and scope, respecting an intervening edit of $edit", async ({ edit, expected, ids }) => {
  const popup = entry(0);
  const away = { ...entry(1), channel: "away" };
  const snapshot = deferred<HistoryEntry[]>();
  mocks.read.mockResolvedValueOnce([popup]).mockReturnValueOnce(snapshot.promise);
  const session = { type: "agent", agentKind: "codex", sessionId: "0" };
  window.history.replaceState({}, "", "/?historyTarget=" + encodeURIComponent(JSON.stringify(session)));
  render();
  await flushPromises();
  const input = view.get<HTMLInputElement>(".search-input");
  const detail = view.get(".detail-id").element;
  const scope = view.get(".scope-btn-label").text();
  expect(scope).not.toContain("All sessions");
  emit("history-open-target", { target: { type: "channel", channel: "away" } });
  await flushPromises();
  expect(view.find(".empty").exists()).toBe(false);
  expect(view.get(".detail-id").element).toBe(detail);
  expect(view.get(".scope-btn-label").text()).toBe(scope);
  expect(input.element.value).toBe("");
  expect(historyList).toHaveBeenLastCalledWith(["away", "auto-reply"]);
  if (edit !== null) {
    await input.setValue("report 0");
    if (!edit) await view.get(".search-clear").trigger("click");
  }
  snapshot.resolve([away, popup]);
  await flushPromises();
  expect(input.element.value).toBe(expected);
  expect(view.get(".scope-btn-label").text()).toBe("All projects · All sessions");
  expect(view.get(".detail-id").text()).toBe(ids[0]);
  expect(view.findAll(".entry")).toHaveLength(ids.length);
});

it("takes the latest open event and waits for a queued refresh containing the target", async () => {
  const init = deferred<Awaited<ReturnType<typeof mocks.init>>>();
  const first = deferred<HistoryEntry[]>();
  mocks.init.mockReturnValueOnce(init.promise);
  const second = deferred<HistoryEntry[]>();
  mocks.read.mockReturnValueOnce(first.promise).mockReturnValueOnce(second.promise);
  render();
  for (const sessionId of ["0", "1"]) {
    emit("history-open-target", { target: { type: "agent", agentKind: "codex", sessionId } });
  }
  init.resolve({ theme: "light", lang: "en", project: "", projectName: "" });
  await flushPromises();
  emit("history-updated");
  first.resolve([entry(0)]);
  await flushPromises();
  expect(mocks.read).toHaveBeenCalledTimes(2);
  expect(view.find(".history-loading").exists()).toBe(true);
  expect(view.find(".detail-id").exists()).toBe(false);
  second.resolve([entry(0), entry(1), entry(51)]);
  await flushPromises();
  expect(view.findAll(".entry")).toHaveLength(2);
  expect(view.get(".detail-id").text()).toBe("1");
});

function hit(title: string, sessionId = title): SessionTitleSearchHit {
  return {
    agentKind: "codex", sessionId, currentTitle: title, lastActiveMs: 1000, titleCount: 1,
    matches: [{ title, fromMs: 1000, toMs: null, src: "agent" }],
  };
}

it("keeps title-only hits during the debounce and read, and shows empty only after the current search settles", async () => {
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
  const next = deferred<SessionTitleSearchHit[]>();
  mocks.search.mockResolvedValueOnce([hit("Orchid")]).mockReturnValueOnce(next.promise);
  mocks.read.mockResolvedValueOnce([entry(0)]);
  render();
  await flushPromises();
  const input = view.get(".search-input");
  await input.setValue("orchid");
  expect(view.find(".empty").exists()).toBe(false);
  expect(view.get("[role=status]").text()).toBe("Loading…");
  await vi.advanceTimersByTimeAsync(150);
  const previous = view.get(".session-row").element;
  await input.setValue("willow");
  await vi.advanceTimersByTimeAsync(149);
  expect(mocks.search).toHaveBeenCalledOnce();
  expect(view.get(".session-row").element).toBe(previous);
  expect(view.get(".entry-list").attributes("aria-busy")).toBe("true");
  await vi.advanceTimersByTimeAsync(1);
  expect(mocks.search).toHaveBeenLastCalledWith("willow");
  expect(view.get(".session-row").element).toBe(previous);
  next.resolve([hit("Willow")]);
  await flushPromises();
  expect(view.get(".session-row").text()).toContain("Willow");
  await input.setValue("missing");
  await vi.advanceTimersByTimeAsync(150);
  expect(view.get(".empty-title").text()).toBe("No matching entries");
  await input.setValue("");
  expect(view.find(".session-row").exists()).toBe(false);
  await flushPromises();
  expect(view.get(".detail-id").text()).toBe("0");
});

it("keeps a scrolled title-only result list on a background snapshot and title refresh", async () => {
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
  mocks.search.mockImplementation(async () => Array.from({ length: 20 }, (_, i) => hit("Orchid " + i)));
  mocks.read.mockImplementation(async () => [entry(0)]);
  render();
  await flushPromises();
  await view.get(".search-input").setValue("orchid");
  await vi.advanceTimersByTimeAsync(150);
  const list = view.get(".entry-list");
  expect(view.findAll(".session-row")).toHaveLength(20);
  list.element.scrollTop = 470;
  await list.trigger("scroll");
  emit("history-updated");
  await flushPromises();
  expect(mocks.search).toHaveBeenCalledTimes(2);
  expect(view.get(".entry-list").element).toBe(list.element);
  expect(list.element.scrollTop).toBe(470);
});

it("deletes the frozen set of matching IDs, including unmounted rows and excluding later arrivals", async () => {
  const records = Array.from({ length: 70 }, (_, i) => entry(i));
  mocks.read.mockResolvedValueOnce(records).mockResolvedValueOnce([entry(71), ...records]).mockResolvedValueOnce([entry(71)]);
  render();
  await flushPromises();
  await view.get(".search-input").setValue("complete");
  await view.get(".clear-btn").trigger("click");
  await view.findAll(".clear-menu button")[0].trigger("click");
  emit("history-updated");
  await flushPromises();
  await view.get(".btn-danger").trigger("click");
  await flushPromises();
  expect(mocks.remove).toHaveBeenCalledWith(records.map(e => e.id));
  expect(view.get(".detail-id").text()).toBe("71");
});

it("refreshes mounted relative timestamps on history updates and uses live time for newly rendered rows", async () => {
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
  const base = 1_700_000_000_000;
  let now = base;
  vi.spyOn(Date, "now").mockImplementation(() => now);
  const records = Array.from({ length: 40 }, (_, i) => ({ ...entry(i), timestampMs: base }));
  const newer = { ...entry(99), timestampMs: base + 5 * 60_000 };
  mocks.read.mockResolvedValueOnce(records).mockResolvedValueOnce([newer, ...records.map(e => ({ ...e }))]);
  mocks.search.mockResolvedValueOnce([{ ...hit("Orchid session", "title-only"), lastActiveMs: base }]);
  vi.spyOn(Element.prototype, "clientHeight", "get").mockReturnValue(640);
  render();
  await flushPromises();
  expect(view.findAll(".entry-time")[0].text()).toBe("just now");

  // Scroll away and back after 5 minutes without a reload: remounted rows read live Date.now().
  now = base + 5 * 60_000;
  const list = view.get(".entry-list");
  list.element.scrollTop = 3200;
  await list.trigger("scroll");
  list.element.scrollTop = 0;
  await list.trigger("scroll");
  expect(view.findAll(".entry-time")[0].text()).toBe("5m ago");

  // Fresh title-search hits also use live Date.now() without waiting for a reload.
  const input = view.get<HTMLInputElement>(".search-input");
  await input.setValue("orchid");
  await vi.advanceTimersByTimeAsync(150);
  await flushPromises();
  expect(view.get(".session-row .entry-time").text()).toBe("5m ago");
  await input.setValue("");
  await nextTick();

  // Advancing further and receiving history-updated invalidates mounted row timestamps.
  now = base + 10 * 60_000;
  emit("history-updated");
  await flushPromises();
  expect(view.findAll(".entry-time").slice(0, 2).map(node => node.text())).toEqual(["5m ago", "10m ago"]);
});

it("selects synchronously, reuses in-flight details and ignores an older response arriving last", async () => {
  mocks.read.mockResolvedValueOnce([entry(0), entry(1), entry(2)]);
  render();
  await flushPromises();
  const list = view.get(".entry-list");
  const slow = deferred<HistoryEntryResponse>();
  const fast = deferred<HistoryEntryResponse>();
  vi.mocked(historyEntry).mockReturnValueOnce(slow.promise).mockReturnValueOnce(fast.promise);
  const [revision] = vi.mocked(historyEntry).mock.calls[0];

  await list.trigger("keydown", { key: "ArrowDown" });
  expect(view.get(".entry.active").text()).toContain("Report 1");
  expect(view.find(".detail-id").exists()).toBe(false);
  expect(view.get(".detail-pane [aria-busy=true]").text()).toBe("Loading…");
  await list.trigger("keydown", { key: "End" });
  await list.trigger("keydown", { key: "ArrowUp" });
  await view.findAll(".entry")[2].trigger("click");
  expect(vi.mocked(historyEntry).mock.calls).toEqual([[revision, "0"], [revision, "1"], [revision, "2"]]);
  expect(view.get(".entry.active").text()).toContain("Report 2");
  fast.resolve({ revision, stale: false, entry: entry(2) });
  await flushPromises();
  const detail = view.get(".detail-id").element;
  expect(detail.textContent).toBe("2");
  slow.resolve({ revision, stale: false, entry: entry(1) });
  await flushPromises();
  expect(view.get(".detail-id").element).toBe(detail);
  expect(detail.textContent).toBe("2");
  await list.trigger("keydown", { key: "Home" });
  expect(view.get(".entry.active").text()).toContain("Report 0");
});

it("clears a pending search immediately and discards its late body hits", async () => {
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
  mocks.read.mockResolvedValueOnce([entry(0), entry(1)]);
  mocks.search.mockResolvedValueOnce([hit("Report 1")]);
  render();
  await flushPromises();
  const input = view.get(".search-input");
  await input.setValue("report 1");
  await vi.advanceTimersByTimeAsync(150);
  expect(view.get(".session-row").text()).toContain("Report 1");
  expect(view.get(".detail-id").text()).toBe("1");

  const search = deferred<HistorySearchResponse>();
  vi.mocked(historySearch).mockReturnValueOnce(search.promise);
  await input.setValue("missing");
  expect(view.get(".entry.active").text()).toContain("Report 1");
  expect(view.get(".entry-list").attributes("aria-busy")).toBe("true");
  const [revision] = vi.mocked(historySearch).mock.calls[1];
  await view.get(".search-clear").trigger("click");
  expect(view.findAll(".entry")).toHaveLength(2);
  expect(view.find(".session-row").exists()).toBe(false);
  expect(view.find(".entry-summary mark").exists()).toBe(false);
  expect(view.get(".entry-list").attributes("aria-busy")).toBeUndefined();
  search.resolve({ revision, stale: false, hitsByWord: [[]] });
  await vi.advanceTimersByTimeAsync(150);
  expect(mocks.search).toHaveBeenCalledOnce();
  expect(view.findAll(".entry")).toHaveLength(2);
  expect(view.get(".detail-id").text()).toBe("1");
});

it.each(["detail", "search"])("coalesces stale responses into one fresh list when %s returns first", async first => {
  const detail = deferred<HistoryEntryResponse>();
  const search = deferred<HistorySearchResponse>();
  const refreshed = deferred<HistoryEntry[]>();
  mocks.read.mockResolvedValueOnce([entry(1)]).mockReturnValueOnce(refreshed.promise);
  vi.mocked(historyEntry).mockReturnValueOnce(detail.promise);
  vi.mocked(historySearch).mockReturnValueOnce(search.promise);
  render();
  await flushPromises();
  const nextRevision = String(Number((await vi.mocked(historyList).mock.results[0].value).revision) + 1);
  await view.get(".search-input").setValue(" Report  2 ");
  const staleDetail = () => detail.resolve({ revision: nextRevision, stale: true, entry: null });
  const staleSearch = () => search.resolve({ revision: nextRevision, stale: true, hitsByWord: [] });
  if (first === "detail") staleDetail();
  else staleSearch();
  await flushPromises();
  expect(historyList).toHaveBeenCalledTimes(2);
  expect(historyList).toHaveBeenLastCalledWith(["report", "2"]);
  if (first === "detail") staleSearch();
  else staleDetail();
  await flushPromises();
  expect(historyList).toHaveBeenCalledTimes(2);
  expect(view.get(".entry.active").text()).toContain("Report 1");
  refreshed.resolve([entry(2), entry(1)]);
  await flushPromises();
  expect(view.findAll(".entry")).toHaveLength(1);
  expect(view.get(".detail-id").text()).toBe("2");
  expect(historyEntry).toHaveBeenCalledTimes(2);
});

it("discards an initial snapshot that became stale while catching up to a typed search", async () => {
  const initial = deferred<HistoryEntry[]>();
  const search = deferred<HistorySearchResponse>();
  mocks.read.mockReturnValueOnce(initial.promise).mockResolvedValueOnce([entry(51), entry(0)]);
  vi.mocked(historySearch).mockReturnValueOnce(search.promise);
  render();
  await flushPromises();
  const input = view.get(".search-input");
  await input.setValue("report 0");
  initial.resolve([entry(0)]);
  await flushPromises();
  expect(view.find(".history-loading").exists()).toBe(true);
  expect(historyEntry).not.toHaveBeenCalled();
  await input.setValue("report 51");
  search.resolve({ revision: "newer", stale: true, hitsByWord: [] });
  await flushPromises();
  expect(historyList).toHaveBeenCalledTimes(2);
  expect(historyList).toHaveBeenLastCalledWith(["report", "51"]);
  expect(historyEntry).toHaveBeenCalledOnce();
  expect(view.get(".detail-id").text()).toBe("51");
});

it("blocks scoped deletion until body hits settle and freezes those IDs until confirmation", async () => {
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
  const search = deferred<HistorySearchResponse>();
  mocks.read.mockResolvedValueOnce([entry(0), entry(1)]).mockResolvedValueOnce([entry(0)]);
  vi.mocked(historySearch).mockReturnValueOnce(search.promise);
  render();
  await flushPromises();
  const input = view.get(".search-input");
  await input.setValue("report 1");
  expect(historySearch).toHaveBeenCalledOnce();
  const [revision] = vi.mocked(historySearch).mock.calls[0];
  await vi.advanceTimersByTimeAsync(150);
  expect(view.get(".entry-list").attributes("aria-busy")).toBe("true");
  expect(view.findAll(".entry")).toHaveLength(2);
  expect(view.find(".empty").exists()).toBe(false);
  await view.get(".clear-btn").trigger("click");
  const scope = view.get<HTMLButtonElement>(".clear-menu button");
  expect(scope.element.disabled).toBe(true);
  await scope.trigger("click");
  expect(view.find(".dialog").exists()).toBe(false);
  search.resolve({ revision, stale: false, hitsByWord: [[0, 1], [1]] });
  await flushPromises();
  expect(view.get(".entry-list").attributes("aria-busy")).toBeUndefined();
  expect(view.get(".detail-id").text()).toBe("1");
  expect(scope.element.disabled).toBe(false);
  await scope.trigger("click");
  await input.setValue("report 0");
  await flushPromises();
  await view.get(".btn-danger").trigger("click");
  await flushPromises();
  expect(mocks.remove).toHaveBeenCalledWith(["1"]);
  expect(view.get(".detail-id").text()).toBe("0");
});

it("refreshes timestamps without reloading detail on an unchanged revision", async () => {
  const start = 1_700_000_000_000;
  const clock = vi.spyOn(Date, "now").mockReturnValue(start);
  mocks.read.mockResolvedValueOnce([entry(0)]);
  render();
  await flushPromises();
  expect(view.get(".entry-time").text()).toBe("just now");
  const snapshot = await vi.mocked(historyList).mock.results[0].value;
  vi.mocked(historyList).mockResolvedValueOnce(snapshot);
  clock.mockReturnValue(start + 3 * 60_000);
  emit("history-updated");
  await flushPromises();
  expect(view.get(".entry-time").text()).toBe("3m ago");
  expect(historyEntry).toHaveBeenCalledOnce();
});

it("uses an in-flight refresh when the previous revision goes stale during a search", async () => {
  const refreshed = deferred<HistoryEntry[]>();
  mocks.read.mockResolvedValueOnce([entry(0)]).mockReturnValueOnce(refreshed.promise);
  render();
  await flushPromises();
  const nextRevision = String(Number((await vi.mocked(historyList).mock.results[0].value).revision) + 1);
  emit("history-updated");
  vi.mocked(historySearch).mockResolvedValueOnce({ revision: nextRevision, stale: true, hitsByWord: [] });
  await view.get(".search-input").setValue("report 1");
  await flushPromises();
  expect(historyList).toHaveBeenCalledTimes(2);
  expect(view.get(".detail-id").text()).toBe("0");
  refreshed.resolve([entry(0), entry(1)]);
  await flushPromises();
  expect(historyList).toHaveBeenCalledTimes(2);
  expect(historySearch).toHaveBeenCalledTimes(2);
  expect(view.get(".detail-id").text()).toBe("1");
  expect(view.findAll(".entry")).toHaveLength(1);
});

it("moves selection to a surviving row when the requested detail has disappeared", async () => {
  mocks.read.mockResolvedValueOnce([entry(0), entry(1)]).mockResolvedValueOnce([entry(1)]);
  vi.mocked(historyEntry).mockImplementationOnce(async revision => ({ revision, stale: false, entry: null }));
  render();
  await flushPromises();
  expect(historyList).toHaveBeenCalledTimes(2);
  expect(view.findAll(".entry")).toHaveLength(1);
  expect(view.get(".entry.active").text()).toContain("Report 1");
  expect(view.get(".detail-id").text()).toBe("1");
});

it.each(["detail", "search"])("never publishes an intermediate in-flight revision after %s observes a newer one", async source => {
  const intermediate = deferred<HistoryEntry[]>();
  const latest = deferred<HistoryEntry[]>();
  mocks.read
    .mockResolvedValueOnce([entry(0), entry(1)])
    .mockReturnValueOnce(intermediate.promise)
    .mockReturnValueOnce(latest.promise);
  render();
  await flushPromises();
  const baseRevision = Number((await vi.mocked(historyList).mock.results[0].value).revision);
  const latestRevision = String(baseRevision + 2);
  expect(view.get(".detail-id").text()).toBe("0");

  // Start an in-flight reload that will resolve with intermediate revision `base + 1` (empty list),
  // while a concurrent read on `base` already observes `base + 2`.
  emit("history-updated");
  if (source === "detail") {
    vi.mocked(historyEntry).mockResolvedValueOnce({ revision: latestRevision, stale: true, entry: null });
    await view.findAll(".entry")[1].trigger("click");
  } else {
    vi.mocked(historySearch).mockResolvedValueOnce({ revision: latestRevision, stale: true, hitsByWord: [] });
    await view.get(".search-input").setValue("report 2");
  }
  await flushPromises();

  intermediate.resolve([]);
  await flushPromises();
  // Must NOT commit empty intermediate revision `base + 1`; must loop and request `base + 2`.
  expect(historyList).toHaveBeenCalledTimes(3);
  expect(view.find(".empty").exists()).toBe(false);

  latest.resolve([entry(2)]);
  await flushPromises();
  expect(historyList).toHaveBeenCalledTimes(3);
  expect(view.findAll(".entry")).toHaveLength(1);
  expect(view.get(".detail-id").text()).toBe("2");
});
