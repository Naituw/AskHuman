import { flushPromises, mount } from "@vue/test-utils";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { i18n } from "../../i18n";
import * as time from "../../lib/relativeTime";
import type { TodoDoneEntry, TodoEntry, TodoGroup, TodoProjectInfo, TodoSyncProject } from "../../lib/types";
import TodosView from "../TodosView.vue";
import AllProjectCard from "./AllProjectCard.vue";
import AllProjectComposer from "./AllProjectComposer.vue";
import TodoAttachmentList from "./TodoAttachmentList.vue";
import { ALL_KEY } from "./todoProjects";

const ipc = vi.hoisted(() => ({
  todosInit: vi.fn(async () => ({ theme: "system", lang: "en" })),
  todoSyncProjects: vi.fn(async (): Promise<TodoSyncProject[]> => []),
  todoSyncProjectDetails: vi.fn(async () => ({ createdOn: {}, doneOn: {}, attachments: {} })),
  todoSyncRemoveProject: vi.fn(),
  todoSyncStatus: vi.fn(async () => ({ supported: false, enabled: false })),
  todosProjects: vi.fn<() => Promise<TodoProjectInfo[]>>(),
  todosProjectsEnriched: vi.fn<() => Promise<TodoProjectInfo[]>>(),
  todosList: vi.fn<(key: string) => Promise<TodoEntry[]>>(),
  todosAllPending: vi.fn<() => Promise<TodoGroup[]>>(),
  todosHistory: vi.fn<(key: string) => Promise<TodoDoneEntry[]>>(),
  todosRestore: vi.fn(),
  todosHistoryClear: vi.fn(),
  todosUpdate: vi.fn(),
  todosReorder: vi.fn(),
  todosAdd: vi.fn(),
}));

const events = vi.hoisted(() => ({
  handlers: new Map<string, (event: { payload: unknown }) => void>(),
  subscribed: vi.fn<() => Promise<void>>(),
  drag: vi.fn(async () => () => {}),
  mark: vi.fn(),
}));

vi.mock("../../lib/ipc", () => ipc);
vi.mock("../../lib/perf", () => ({ mark: events.mark, enable: vi.fn() }));
vi.mock("../../lib/theme", () => ({ applyTheme: vi.fn() }));
vi.mock("@tauri-apps/api/event", () => ({
  listen: async (name: string, handler: (event: { payload: unknown }) => void) => {
    if (name === "todos-updated") await events.subscribed();
    events.handlers.set(name, handler);
    return () => events.handlers.delete(name);
  },
}));
vi.mock("@tauri-apps/api/webview", () => ({
  getCurrentWebview: () => ({ onDragDropEvent: events.drag }),
}));
vi.mock("@tauri-apps/plugin-dialog", () => ({ open: vi.fn() }));
vi.mock("@crabnebula/tauri-plugin-drag", () => ({ startDrag: vi.fn() }));

function deferred<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>(accept => { resolve = accept; });
  return { promise, resolve };
}

const A = "/alpha";
const B = "/bravo";
const project = (key: string, history = 0, count = 1): TodoProjectInfo =>
  ({ key, name: key.slice(1), history, count, section: count || history ? "withTodos" : "recent" });
const todo = (text: string, id = text): TodoEntry => ({ id, text, createdAtMs: 1 });
const done = (text: string): TodoDoneEntry => ({ ...todo(text), doneAtMs: 2 });
const groups = () => [A, B].map(key => ({ key, entries: [todo(key)] }));
let projects: TodoProjectInfo[];
function update() {
  events.handlers.get("todos-updated")!({ payload: null });
}

function open(key = A) {
  window.history.replaceState(null, "", key === ALL_KEY ? "/" : "?" + new URLSearchParams({ project: key }));
  return mount(TodosView, { attachTo: document.body, global: { plugins: [i18n] } });
}
let view: ReturnType<typeof open>;
const select = (key: string) => view.get(`[data-key="${key}"]`).trigger("click");
const toggle = () => view.get(".td-hist-toggle").trigger("click");
const pending = () => view.findAll(".td-list:not(.td-hist-list) .td-text").map(row => row.text());
const history = () => view.findAll(".td-hist-row .td-text").map(row => row.text());

beforeEach(() => {
  vi.clearAllMocks();
  events.handlers.clear();
  i18n.global.locale.value = "en";
  Element.prototype.scrollIntoView = vi.fn();
  projects = [project(A, 2), project(B, 1)];
  ipc.todosProjects.mockImplementation(async () => structuredClone(projects));
  ipc.todosProjectsEnriched.mockImplementation(async () => structuredClone(projects));
  ipc.todosAllPending.mockImplementation(async () => groups());
  ipc.todosList.mockImplementation(async key => [todo(key)]);
  ipc.todosHistory.mockImplementation(async key => key === A ? [done("one"), done("two")] : [done("three")]);
});

afterEach(() => {
  if (view.exists()) view.unmount();
  vi.useRealTimers();
  vi.restoreAllMocks();
  window.history.replaceState(null, "", "/");
});

describe("TodosView snapshot ownership", () => {
  it("still loads and disposes every event subscription when drag registration rejects", async () => {
    const warning = vi.spyOn(console, "warn").mockImplementation(() => {});
    const failure = new Error("Drag unavailable");
    events.drag.mockRejectedValueOnce(failure);
    view = open();
    await flushPromises();
    expect(warning).toHaveBeenCalledWith("todos listener registration failed", failure);
    expect(pending()).toEqual([A]);
    expect(events.handlers.size).toBe(5);
    update();
    await flushPromises();
    expect(ipc.todosList).toHaveBeenCalledTimes(2);
    view.unmount();
    expect(events.handlers.size).toBe(0);
  });

  it("disposes registrations individually even when a subscription outlives the view", async () => {
    const ready = deferred<void>();
    const stopDrag = vi.fn();
    events.drag.mockResolvedValueOnce(stopDrag);
    events.subscribed.mockReturnValueOnce(ready.promise);
    view = open();
    await flushPromises();
    expect(events.handlers.size).toBe(4);
    view.unmount();
    expect(stopDrag).toHaveBeenCalledOnce();
    expect(events.handlers.size).toBe(0);
    ready.resolve();
    await flushPromises();
    expect(events.handlers.size).toBe(0);
    expect(ipc.todosProjects).not.toHaveBeenCalled();
  });

  it("does not declare an empty snapshot or mark a paint before the first live projects arrive", async () => {
    vi.useFakeTimers({ toFake: ["requestAnimationFrame", "cancelAnimationFrame"] });
    projects = [];
    const live = deferred<TodoProjectInfo[]>();
    ipc.todosProjectsEnriched.mockReturnValueOnce(live.promise);
    ipc.todosAllPending.mockResolvedValueOnce([]);
    view = open(ALL_KEY);
    await flushPromises();
    expect(view.find(".empty-title").exists()).toBe(false);
    expect(view.find(".td-loading").exists()).toBe(true);
    expect(events.mark).not.toHaveBeenCalledWith("todos.fe.dataReady");
    live.resolve([project("/live", 0, 0)]);
    await flushPromises();
    expect(view.find('[data-all-project="/live"]').exists()).toBe(true);
    expect(events.mark).toHaveBeenCalledWith("todos.fe.dataReady");
    expect(events.mark).not.toHaveBeenCalledWith("todos.fe.firstPaint");
    vi.advanceTimersToNextFrame();
    vi.advanceTimersToNextFrame();
    expect(events.mark).toHaveBeenCalledWith("todos.fe.firstPaint");
  });

  it("accepts live-only projects after a selection change during enrichment", async () => {
    const live = deferred<TodoProjectInfo[]>();
    ipc.todosProjectsEnriched.mockReturnValueOnce(live.promise);
    view = open();
    await flushPromises();
    await select(B);
    await flushPromises();
    live.resolve([...projects, project("/live", 0, 0)]);
    await flushPromises();
    expect(view.find('[data-key="/live"]').exists()).toBe(true);
    expect(pending()).toEqual([B]);
    expect(ipc.todosProjectsEnriched).toHaveBeenCalledOnce();
  });

  it("does not mark startup complete when a superseded initial list returns", async () => {
    vi.useFakeTimers({ toFake: ["requestAnimationFrame", "cancelAnimationFrame"] });
    const a = deferred<TodoEntry[]>();
    const b = deferred<TodoEntry[]>();
    ipc.todosList.mockReturnValueOnce(a.promise).mockReturnValueOnce(b.promise);
    view = open();
    await flushPromises();
    await select(B);
    await flushPromises();
    a.resolve([todo("obsolete")]);
    await flushPromises();
    vi.advanceTimersToNextFrame();
    vi.advanceTimersToNextFrame();
    expect(events.mark).not.toHaveBeenCalledWith("todos.fe.dataReady");
    expect(events.mark).not.toHaveBeenCalledWith("todos.fe.firstPaint");
    b.resolve([todo("accepted")]);
    await flushPromises();
    expect(pending()).toEqual(["accepted"]);
    expect(events.mark).toHaveBeenCalledWith("todos.fe.dataReady");
    vi.advanceTimersToNextFrame();
    vi.advanceTimersToNextFrame();
    expect(events.mark).toHaveBeenCalledWith("todos.fe.firstPaint");
  });

  it("opens the requested discussion on the winning snapshot after a superseding update", async () => {
    const entry = { ...todo("answer me"), waiting: { itemId: "q", askedAtMs: 1, question: "?", open: 1 } };
    ipc.todosAllPending.mockResolvedValueOnce([{ key: A, entries: [entry] }]);
    view = open(ALL_KEY);
    await flushPromises();
    const original = deferred<TodoEntry[]>();
    const winner = deferred<TodoEntry[]>();
    ipc.todosList.mockReturnValueOnce(original.promise).mockReturnValueOnce(winner.promise);
    await view.get(".td-waiting-tag").trigger("click");
    update();
    await flushPromises();
    expect(ipc.todosList).toHaveBeenCalledTimes(2);
    original.resolve([]);
    await flushPromises();
    expect(view.find(".empty-title").exists()).toBe(false);
    winner.resolve([entry]);
    await flushPromises();
    expect(view.get(".td-detail-todo").text()).toBe(entry.text);
  });

  it("only offers iCloud removal once the selected project's pending count is known", async () => {
    ipc.todoSyncProjects.mockResolvedValueOnce([
      { identity: "example.invalid/team/bravo", keys: [B], cloudKey: null, macs: [] },
    ]);
    view = open();
    await flushPromises();
    const list = deferred<TodoEntry[]>();
    ipc.todosList.mockReturnValueOnce(list.promise);
    await select(B);
    await view.get(".td-menu-wrap .td-icon-btn").trigger("click");
    const remove = view.get(".td-menu-danger");
    expect(remove.attributes("disabled")).toBeDefined();
    await remove.trigger("click");
    await flushPromises();
    expect(view.find(".td-dialog").exists()).toBe(false);
    list.resolve([todo("one"), todo("two")]);
    await flushPromises();
    expect(remove.attributes("disabled")).toBeUndefined();
    await remove.trigger("click");
    await flushPromises();
    expect(view.get(".td-dialog").text()).toContain("todos (2) and its history (1)");
    expect(ipc.todoSyncRemoveProject).not.toHaveBeenCalled();
  });

  it("subscribes concurrently before reading data and never shows an initial empty state", async () => {
    const ready = deferred<void>();
    const first = deferred<TodoGroup[]>();
    events.subscribed.mockReturnValueOnce(ready.promise);
    ipc.todosAllPending.mockReturnValueOnce(first.promise);
    view = open(ALL_KEY);
    await flushPromises();
    expect(events.drag).toHaveBeenCalledOnce();
    expect(events.handlers.has("preview-index")).toBe(true);
    expect(ipc.todosProjects).not.toHaveBeenCalled();
    expect(view.find(".empty-title").exists()).toBe(false);
    ready.resolve();
    await flushPromises();
    expect(ipc.todosAllPending).toHaveBeenCalledOnce();
    expect(view.find(".td-loading").exists()).toBe(true);
    expect(view.find(".empty-title").exists()).toBe(false);
    first.resolve(groups());
    await flushPromises();
    expect(view.findAll(".td-all-card")).toHaveLength(2);
  });

  it("never paints A under B, even if A resolves last", async () => {
    const a = deferred<TodoEntry[]>();
    const b = deferred<TodoEntry[]>();
    ipc.todosList.mockReturnValueOnce(a.promise).mockReturnValueOnce(b.promise);
    view = open(ALL_KEY);
    await flushPromises();
    await select(A);
    expect(ipc.todosList).toHaveBeenCalledWith(A);
    await select(B);
    expect(ipc.todosList).toHaveBeenCalledWith(B);
    expect(view.get(".td-project").text()).toBe("bravo");
    expect(view.get(".td-hist-count").text()).toBe("1");
    expect(view.find(".td-row").exists()).toBe(false);
    expect(view.find(".empty-title").exists()).toBe(false);
    expect(view.find(".td-loading").exists()).toBe(true);
    b.resolve([todo("B pending")]);
    await flushPromises();
    expect(pending()).toEqual(["B pending"]);
    a.resolve([todo("late A")]);
    await flushPromises();
    expect(pending()).toEqual(["B pending"]);
    expect(view.get(".td-project").text()).toBe("bravo");
    expect(ipc.todosHistory).not.toHaveBeenCalled();
  });

  it("invalidates a prior visit to the same project and a late All response", async () => {
    view = open();
    await flushPromises();
    const old = deferred<TodoEntry[]>();
    ipc.todosList.mockReturnValueOnce(old.promise);
    update();
    await flushPromises();
    const all = deferred<TodoGroup[]>();
    ipc.todosAllPending.mockReturnValueOnce(all.promise);
    await select(ALL_KEY);
    await flushPromises();
    const latest = deferred<TodoEntry[]>();
    ipc.todosList.mockReturnValueOnce(latest.promise);
    await select(A);
    await flushPromises();
    old.resolve([todo("stale")]);
    all.resolve(groups());
    await flushPromises();
    expect(view.get(".td-project").text()).toBe("alpha");
    expect(view.find(".td-row").exists()).toBe(false);
    expect(view.find(".empty-title").exists()).toBe(false);
    latest.resolve([todo("fresh")]);
    await flushPromises();
    expect(pending()).toEqual(["fresh"]);
  });

  it("clears previously visible rows while switching, retaining the new project's exact badge", async () => {
    view = open();
    await flushPromises();
    await toggle();
    await flushPromises();
    expect(history()).toHaveLength(2);
    const slow = deferred<TodoEntry[]>();
    ipc.todosList.mockReturnValueOnce(slow.promise);
    await select(B);
    expect(pending()).toEqual([]);
    expect(history()).toEqual([]);
    expect(view.find(".empty").exists()).toBe(false);
    expect(view.get(".td-hist-count").text()).toBe("1");
    slow.resolve([]);
    await flushPromises();
    expect(view.find(".empty-title").exists()).toBe(true);
  });
});

describe("TodosView history", () => {
  it("removes a restored row from old history when reopened during a pending-only read", async () => {
    view = open();
    await flushPromises();
    await toggle();
    await flushPromises();
    const metadata = deferred<TodoProjectInfo[]>();
    const list = deferred<TodoEntry[]>();
    const finished = deferred<TodoDoneEntry[]>();
    ipc.todosProjects.mockReturnValueOnce(metadata.promise);
    ipc.todosList.mockReturnValueOnce(list.promise);
    ipc.todosHistory.mockReturnValueOnce(finished.promise);
    update();
    await toggle();
    projects = [project(A, 1, 2)];
    metadata.resolve(projects);
    await flushPromises();
    expect(ipc.todosList).toHaveBeenCalledTimes(2);
    expect(ipc.todosHistory).toHaveBeenCalledOnce();
    await toggle();
    expect(history()).toEqual(["one", "two"]);
    list.resolve([todo(A), todo("restored", "one")]);
    await flushPromises();
    expect(ipc.todosHistory).toHaveBeenCalledTimes(2);
    expect(pending()).toEqual([A, "restored"]);
    expect(history()).toEqual(["two"]);
    expect(view.get(".td-hist-count").text()).toBe("1");
    finished.resolve([done("latest")]);
    await flushPromises();
    expect(history()).toEqual(["latest"]);
  });

  it("keeps history accessible for an unlisted project with no pending entries", async () => {
    projects = [];
    ipc.todosList.mockResolvedValueOnce([]);
    view = open();
    await flushPromises();
    expect(ipc.todosHistory).not.toHaveBeenCalled();
    expect(view.find(".td-hist-count").exists()).toBe(false);
    await toggle();
    await flushPromises();
    expect(ipc.todosHistory).toHaveBeenCalledWith(A);
    expect(view.get(".td-hist-count").text()).toBe("2");
    expect(history()).toEqual(["one", "two"]);
  });

  it.each(["pending", "history"])("publishes both sides of a restore together when %s resolves first", async first => {
    projects = [project(A, 1, 0)];
    ipc.todosList.mockResolvedValueOnce([]);
    ipc.todosHistory.mockResolvedValueOnce([done("move")]);
    view = open();
    await flushPromises();
    await toggle();
    await flushPromises();
    const list = deferred<TodoEntry[]>();
    const finished = deferred<TodoDoneEntry[]>();
    projects = [project(A)];
    ipc.todosList.mockReturnValueOnce(list.promise);
    ipc.todosHistory.mockReturnValueOnce(finished.promise);
    await view.get(".td-check-hist").trigger("click");
    await flushPromises();
    expect(ipc.todosList).toHaveBeenCalledTimes(2);
    expect(ipc.todosHistory).toHaveBeenCalledTimes(2);
    if (first === "pending") list.resolve([todo("move")]);
    else finished.resolve([]);
    await flushPromises();
    expect(pending()).toEqual([]);
    expect(history()).toEqual(["move"]);
    expect(view.get(".td-hist-count").text()).toBe("1");
    if (first === "pending") finished.resolve([]);
    else list.resolve([todo("move")]);
    await flushPromises();
    expect(pending()).toEqual(["move"]);
    expect(history()).toEqual([]);
    expect(view.get(".td-hist-count").text()).toBe("0");
  });

  it("keeps the pending row until a completion can appear in expanded history", async () => {
    projects = [project(A)];
    ipc.todosHistory.mockResolvedValueOnce([]);
    view = open();
    await flushPromises();
    await toggle();
    await flushPromises();
    const finished = deferred<TodoDoneEntry[]>();
    projects = [project(A, 1, 0)];
    ipc.todosList.mockResolvedValueOnce([]);
    ipc.todosHistory.mockReturnValueOnce(finished.promise);
    update();
    await flushPromises();
    expect(pending()).toEqual([A]);
    expect(history()).toEqual([]);
    expect(view.find(".empty-title").exists()).toBe(false);
    finished.resolve([done(A)]);
    await flushPromises();
    expect(pending()).toEqual([]);
    expect(history()).toEqual([A]);
    expect(view.get(".td-hist-count").text()).toBe("1");
  });

  it("refreshes relative labels on the periodic clock in pending and memoized history rows", async () => {
    vi.useFakeTimers({ toFake: ["Date", "setInterval", "clearInterval"] });
    ipc.todosList.mockResolvedValueOnce([{ ...todo("new"), createdAtMs: Date.now() }]);
    ipc.todosHistory.mockResolvedValueOnce([{ ...done("finished"), doneAtMs: Date.now() }]);
    view = open();
    await flushPromises();
    await toggle();
    await flushPromises();
    const labels = () => view.findAll(".td-time").map(element => element.text());
    expect(labels()).toEqual(["just now", "just now"]);
    vi.advanceTimersByTime(30_000);
    await flushPromises();
    expect(labels()).toEqual(["30s ago", "30s ago"]);
  });

  it("fetches only on expansion, shares an in-flight read, and caches each project", async () => {
    const first = deferred<TodoDoneEntry[]>();
    ipc.todosHistory.mockReturnValueOnce(first.promise);
    view = open();
    await flushPromises();
    expect(ipc.todosHistory).not.toHaveBeenCalled();
    expect(view.get(".td-hist-count").text()).toBe("2");
    await toggle();
    expect(ipc.todosHistory).toHaveBeenCalledWith(A);
    expect(view.find(".td-hist-loading").exists()).toBe(true);
    expect(view.get(".td-hist-count").text()).toBe("2");
    await toggle();
    await toggle();
    expect(ipc.todosHistory).toHaveBeenCalledOnce();
    first.resolve([done("a1"), done("a2")]);
    await flushPromises();
    expect(history()).toEqual(["a1", "a2"]);
    await select(B);
    await flushPromises();
    expect(ipc.todosHistory).toHaveBeenCalledOnce();
    await toggle();
    await flushPromises();
    expect(history()).toEqual(["three"]);
    await select(A);
    await flushPromises();
    await toggle();
    expect(history()).toEqual(["a1", "a2"]);
    expect(ipc.todosHistory).toHaveBeenCalledTimes(2);
  });

  it("ignores stale history, invalidates collapsed caches and keeps visible rows during refresh", async () => {
    const old = deferred<TodoDoneEntry[]>();
    ipc.todosHistory.mockReturnValueOnce(old.promise);
    view = open();
    await flushPromises();
    await toggle();
    await select(B);
    await flushPromises();
    await toggle();
    await flushPromises();
    old.resolve([done("wrong project")]);
    await flushPromises();
    expect(history()).toEqual(["three"]);
    const refresh = deferred<TodoDoneEntry[]>();
    ipc.todosHistory.mockReturnValueOnce(refresh.promise);
    update();
    await flushPromises();
    expect(history()).toEqual(["three"]);
    await toggle();
    await toggle();
    expect(view.find(".td-hist-loading").exists()).toBe(false);
    expect(history()).toEqual(["three"]);
    refresh.resolve([done("latest")]);
    await flushPromises();
    expect(history()).toEqual(["latest"]);
    await toggle();
    update();
    await flushPromises();
    expect(ipc.todosHistory).toHaveBeenCalledTimes(3);
    await toggle();
    await flushPromises();
    expect(ipc.todosHistory).toHaveBeenCalledTimes(4);
    expect(history()).toEqual(["three"]);
  });

  it("refreshes the expanded history, badge and pending list on restore and clear", async () => {
    view = open();
    await flushPromises();
    await toggle();
    await flushPromises();
    projects = [project(A, 1, 2), project(B)];
    ipc.todosList.mockResolvedValue([todo(A), todo("one")]);
    ipc.todosHistory.mockResolvedValue([done("two")]);
    await view.get(".td-check-hist").trigger("click");
    await flushPromises();
    expect(ipc.todosRestore).toHaveBeenCalledWith(A, "one");
    expect(pending()).toEqual([A, "one"]);
    expect(history()).toEqual(["two"]);
    expect(view.get(".td-hist-count").text()).toBe("1");
    await view.get(".td-hist .td-clear").trigger("click");
    await flushPromises();
    expect(view.get(".td-dialog").text()).toContain("1");
    projects = [project(A, 0, 2), project(B)];
    ipc.todosHistory.mockResolvedValue([]);
    await view.get(".td-btn-danger").trigger("click");
    await flushPromises();
    expect(ipc.todosHistoryClear).toHaveBeenCalledWith(A);
    expect(history()).toEqual([]);
    expect(view.find(".td-hist .td-clear").exists()).toBe(false);
  });

  it("does no timestamp formatting on add-box input and only mounts tooltips on demand", async () => {
    const relative = vi.spyOn(time, "relativeTimeLabel");
    const absolute = vi.spyOn(time, "absoluteTimeLabel");
    projects = [project(A, 100)];
    ipc.todosHistory.mockResolvedValue(Array.from({ length: 100 }, (_, i) => done(String(i))));
    view = open();
    await flushPromises();
    await toggle();
    await flushPromises();
    expect(history()).toHaveLength(100);
    expect(relative).toHaveBeenCalledTimes(101);
    expect(absolute).not.toHaveBeenCalled();
    expect(view.findAllComponents(TodoAttachmentList)).toHaveLength(0);
    relative.mockClear();
    await view.get(".td-input").setValue("x");
    expect(relative).not.toHaveBeenCalled();
    expect(absolute).not.toHaveBeenCalled();
    const anchor = view.get(".td-hist-row .td-time-anchor");
    await anchor.trigger("mouseenter");
    expect(view.findAll(".td-time-tip")).toHaveLength(1);
    expect(absolute).toHaveBeenCalledOnce();
    await anchor.trigger("mouseleave");
    expect(view.find(".td-time-tip").exists()).toBe(false);
    await anchor.trigger("focus");
    expect(absolute).toHaveBeenCalledTimes(2);
    await anchor.trigger("blur");
    expect(view.find(".td-time-tip").exists()).toBe(false);
  });
});

describe("TodosView refresh cost and interaction state", () => {
  it("keeps the previous All Todos counts until the matching aggregate rows arrive", async () => {
    projects = [project(A, 0, 0)];
    ipc.todosAllPending.mockResolvedValueOnce([]);
    view = open(ALL_KEY);
    await flushPromises();
    const count = () => view.get(".td-side-row.selected .td-side-count").text();
    expect(count()).toBe("0");
    const aggregate = deferred<TodoGroup[]>();
    ipc.todosAllPending.mockReturnValueOnce(aggregate.promise);
    projects = [project(A)];
    update();
    await flushPromises();
    expect(ipc.todosAllPending).toHaveBeenCalledTimes(2);
    expect(count()).toBe("0");
    aggregate.resolve([{ key: A, entries: [todo("first")] }]);
    await flushPromises();
    expect(count()).toBe("1");
    expect(view.find(".empty-title").exists()).toBe(false);
    expect(view.get(".td-all-text").text()).toBe("first");
  });

  it("coalesces a burst into one trailing read and ignores unchanged enrichment and groups", async () => {
    const relative = vi.spyOn(time, "relativeTimeLabel");
    const enriched = deferred<TodoProjectInfo[]>();
    ipc.todosProjectsEnriched.mockReturnValueOnce(enriched.promise);
    view = open(ALL_KEY);
    await flushPromises();
    const cards = view.findAllComponents(AllProjectCard);
    const original = cards.map(card => card.props("group"));
    expect(view.findAllComponents(AllProjectComposer)).toHaveLength(0);
    relative.mockClear();
    enriched.resolve(structuredClone(projects));
    await flushPromises();
    expect(relative).not.toHaveBeenCalled();
    await cards[0].get(".td-all-composer-trigger").trigger("click");
    expect(view.findAllComponents(AllProjectComposer)).toHaveLength(1);
    const draft = view.get<HTMLTextAreaElement>(".td-all-textarea");
    await draft.setValue("unfinished");
    relative.mockClear();
    const slow = deferred<TodoGroup[]>();
    ipc.todosAllPending.mockReturnValueOnce(slow.promise);
    update();
    await flushPromises();
    update();
    update();
    update();
    await flushPromises();
    expect(ipc.todosAllPending).toHaveBeenCalledTimes(2);
    expect(ipc.todosProjects).toHaveBeenCalledTimes(2);
    slow.resolve([]);
    await flushPromises();
    expect(ipc.todosAllPending).toHaveBeenCalledTimes(3);
    expect(ipc.todosProjects).toHaveBeenCalledTimes(3);
    expect(ipc.todosProjectsEnriched).toHaveBeenCalledOnce();
    cards.forEach((card, i) => expect(card.props("group")).toBe(original[i]));
    expect(relative).not.toHaveBeenCalled();
    expect(view.get(".td-all-textarea").element).toBe(draft.element);
    expect(draft.element.value).toBe("unfinished");
    expect(view.find(".empty-title").exists()).toBe(false);
  });

  it("keeps unchanged cards stable when enrichment adds a project or a sibling changes", async () => {
    const relative = vi.spyOn(time, "relativeTimeLabel");
    const live = project("/live", 0, 0);
    const enriched = deferred<TodoProjectInfo[]>();
    ipc.todosProjectsEnriched.mockReturnValueOnce(enriched.promise);
    view = open(ALL_KEY);
    await flushPromises();
    const first = view.getComponent(AllProjectCard);
    const original = first.props("group");
    relative.mockClear();
    enriched.resolve([...structuredClone(projects), live]);
    await flushPromises();
    expect(view.findAllComponents(AllProjectCard)).toHaveLength(3);
    expect(relative).not.toHaveBeenCalled();
    ipc.todosAllPending.mockResolvedValue([groups()[0], { key: B, entries: [todo("changed", B)] }]);
    update();
    await flushPromises();
    expect(view.get(`[data-all-project="${B}"] .td-text`).text()).toBe("changed");
    expect(view.findAllComponents(AllProjectCard)).toHaveLength(3);
    expect(first.props("group")).toBe(original);
    expect(relative).toHaveBeenCalledOnce();
  });

  it("retains the inline draft and focus when a project moves out of the empty section", async () => {
    projects = [project(A), project(B, 0, 0)];
    ipc.todosAllPending.mockResolvedValue([groups()[0]]);
    view = open(ALL_KEY);
    await flushPromises();
    await view.get(".td-all-empty-list .td-all-composer-trigger").trigger("click");
    await flushPromises();
    await view.get(".td-all-textarea").setValue("keep this draft");
    projects = [project(A), project(B)];
    ipc.todosAllPending.mockResolvedValue(groups());
    update();
    await flushPromises();
    const editor = view.get<HTMLTextAreaElement>(`[data-all-project="${B}"] .td-all-textarea`);
    expect(view.find(".td-all-empty-list").exists()).toBe(false);
    expect(editor.element.value).toBe("keep this draft");
    expect(document.activeElement).toBe(editor.element);
  });

  it("keeps a submission busy across a card remount and preserves edits made while it was pending", async () => {
    const submitted = deferred<TodoEntry>();
    ipc.todosAdd.mockReturnValueOnce(submitted.promise);
    projects = [project(A), project(B, 0, 0)];
    ipc.todosAllPending.mockResolvedValueOnce([groups()[0]]);
    view = open(ALL_KEY);
    await flushPromises();
    await view.get(".td-all-empty-list .td-all-composer-trigger").trigger("click");
    await view.get(".td-all-textarea").setValue("first");
    await view.get(".td-all-btn-add").trigger("click");
    expect(ipc.todosAdd).toHaveBeenCalledOnce();
    projects = [project(A), project(B)];
    update();
    await flushPromises();
    expect(view.find(".td-all-empty-list").exists()).toBe(false);
    expect(view.get(".td-all-btn-add").attributes("disabled")).toBeDefined();
    const editor = view.get<HTMLTextAreaElement>(".td-all-textarea");
    await editor.setValue("new draft");
    await editor.trigger("keydown", { key: "Enter", ctrlKey: true });
    expect(ipc.todosAdd).toHaveBeenCalledOnce();
    submitted.resolve(todo("first"));
    await flushPromises();
    expect(view.get<HTMLTextAreaElement>(".td-all-textarea").element.value).toBe("new draft");
    expect(view.get(".td-all-btn-add").attributes("disabled")).toBeUndefined();
  });

  it("rejects late enrichment and skips the duplicate enrichment after a mutation echo", async () => {
    const first = deferred<TodoProjectInfo[]>();
    ipc.todosProjectsEnriched.mockReturnValueOnce(first.promise);
    view = open();
    await flushPromises();
    projects = [project(A, 2, 2), project(B)];
    ipc.todosAdd.mockResolvedValue(todo("second"));
    ipc.todosList.mockResolvedValue([todo(A), todo("second")]);
    await view.get(".td-input").setValue("second");
    await view.get(".td-btn-add").trigger("click");
    await flushPromises();
    expect(ipc.todosProjectsEnriched).toHaveBeenCalledTimes(2);
    first.resolve([project(A, 1), project(B)]);
    await flushPromises();
    expect(view.get(".td-hist-count").text()).toBe("2");
    const last = view.findAll(".td-row")[1].element;
    update();
    await flushPromises();
    expect(ipc.todosProjectsEnriched).toHaveBeenCalledTimes(2);
    expect(view.findAll(".td-row")[1].element).toBe(last);
    expect(ipc.todosHistory).not.toHaveBeenCalled();
  });

  it("discards an edit response from A while B is still loading", async () => {
    view = open();
    await flushPromises();
    const save = deferred<TodoEntry>();
    const list = deferred<TodoEntry[]>();
    ipc.todosUpdate.mockReturnValueOnce(save.promise);
    ipc.todosList.mockReturnValueOnce(list.promise);
    await view.get(".td-edit-btn").trigger("click");
    await view.get(".td-edit").setValue("update");
    await view.get(".td-edit-save").trigger("click");
    await select(B);
    save.resolve(todo("update", A));
    await flushPromises();
    expect(view.find(".td-row").exists()).toBe(false);
    list.resolve([todo("B")]);
    await flushPromises();
    expect(pending()).toEqual(["B"]);
  });

  it("preserves the discussion, editing focus, scroll and drafts across a same-count edit", async () => {
    view = open();
    await flushPromises();
    await toggle();
    await flushPromises();
    await view.get(".td-thread-chip").trigger("click");
    const thread = view.get<HTMLTextAreaElement>(".td-composer-input");
    await thread.setValue("new reply");
    await view.get(".td-input").setValue("next idea");
    await view.get(".td-edit-btn").trigger("click");
    const edit = view.get<HTMLTextAreaElement>(".td-edit");
    await edit.setValue("local draft");
    const body = view.get(".td-body").element;
    body.scrollTop = 120;
    ipc.todosList.mockResolvedValue([todo("external edit", A)]);
    update();
    await flushPromises();
    expect(view.get(".td-detail-todo").text()).toBe("external edit");
    expect(view.get(".td-composer-input").element).toBe(thread.element);
    expect(thread.element.value).toBe("new reply");
    expect(document.activeElement).toBe(edit.element);
    expect(edit.element.value).toBe("local draft");
    expect(view.get<HTMLTextAreaElement>(".td-input").element.value).toBe("next idea");
    expect(history()).toHaveLength(2);
    expect(body.scrollTop).toBe(120);
    ipc.todosUpdate.mockResolvedValue(todo("local draft", A));
    await view.get(".td-edit-save").trigger("click");
    await flushPromises();
    expect(ipc.todosUpdate).toHaveBeenCalledWith(A, A, A, [], "local draft", [], []);
    expect(pending()).toEqual(["local draft"]);
  });

  it("keeps keyboard selection and persists the reordered shallow list", async () => {
    ipc.todosList.mockResolvedValue([todo("one"), todo("two")]);
    view = open();
    await flushPromises();
    const rows = view.findAll(".td-row");
    await rows[0].trigger("click");
    await rows[0].trigger("keydown", { key: "ArrowDown" });
    await flushPromises();
    expect(document.activeElement).toBe(rows[1].element);
    rows[0].get(".td-handle").element.dispatchEvent(new PointerEvent("pointerdown", { button: 0 }));
    await rows[1].trigger("pointerenter");
    expect(pending()).toEqual(["two", "one"]);
    window.dispatchEvent(new Event("pointerup"));
    await flushPromises();
    expect(ipc.todosReorder).toHaveBeenCalledWith(A, ["two", "one"]);
  });
});
