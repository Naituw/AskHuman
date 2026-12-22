import { mount, flushPromises, type VueWrapper } from "@vue/test-utils";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import NewTaskForm from "./NewTaskForm.vue";
import { connectDesktopV7, type DesktopV7Client } from "../../lib/desktopV7";
import {
  agentTaskReadiness,
  agentTaskWorkspaceAdd,
  agentTaskWorkspacePin,
  newTaskInit,
  newTaskProjects,
  newTaskProjectsRefreshed,
  todosList,
} from "../../lib/ipc";
import { i18n } from "../../i18n";
import type { NewTaskOptions, NewTaskProject } from "../../lib/types";

const api = vi.hoisted(() => ({ launch: vi.fn(), options: vi.fn(), init: vi.fn() }));
vi.mock("../../lib/desktopV7", () => ({ connectDesktopV7: vi.fn(async () => null) }));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn(async () => vi.fn()) }));
vi.mock("../../lib/ipc", () => ({
  agentTaskReadiness: vi.fn(async () => ["codex", "claude", "pi"].map((kind) => ({ kind, label: kind, ready: true, binaryReady: true, integrationReady: true, lifecycleReady: true, integrationMode: "mcp", launchSupported: true }))),
  agentTaskWorkspaceAdd: vi.fn(async () => ({})),
  agentTaskWorkspacePin: vi.fn(async () => undefined),
  codexLaunchStatus: vi.fn(async () => ({ preference: "desktop", target: "desktop", desktopAvailable: true, terminalAvailable: false, integrated: true })),
  cursorLaunchStatus: vi.fn(async () => null),
  antigravityLaunchStatus: vi.fn(async () => null),
  dshLaunchStatus: vi.fn(async () => null),
  newTaskInit: api.init,
  newTaskOptions: api.options, newTaskLaunch: api.launch,
  newTaskSkills: vi.fn(async () => ({ skills: [], deliveryMode: "nativeMulti", truncated: false })),
  newTaskProjects: vi.fn(async () => []), newTaskProjectsRefreshed: vi.fn(async () => []),
  openPath: vi.fn(), openSettings: vi.fn(), projectKeyOf: vi.fn(async () => "/project"), todosList: vi.fn(async () => []),
}));
function options(): NewTaskOptions {
  return { listed: true, speedControl: true, maxControl: false,
    models: [
      { id: "fast", label: "Fast model", efforts: ["medium", "high"], fastSupported: true },
      { id: "slow", label: "Slow model", efforts: ["low"], fastSupported: false },
    ], default: { label: "Fast model", efforts: ["medium", "high"], defaultEffort: "medium" },
  };
}
let wrapper: VueWrapper;
beforeEach(() => {
  localStorage.clear(); api.launch.mockReset().mockResolvedValue(undefined);
  api.init.mockReset().mockResolvedValue({ popupSubmitKey: "cmdEnter", permissionPrompt: "agent-default" });
  api.options.mockReset().mockResolvedValue(options()); i18n.global.locale.value = "en";
});
afterEach(() => wrapper?.unmount());

async function form() {
  wrapper = mount(NewTaskForm, { props: { lockProject: "/project" }, global: { plugins: [i18n] } });
  await flushPromises(); await wrapper.findAll(".nt-agent")[0].trigger("click"); await flushPromises();
  await wrapper.get("textarea").setValue("Task");
}
async function openModelMenu(w = wrapper) {
  if (!w.find('[data-testid="nt-task-settings"]').exists()) {
    await w.get('[data-testid="nt-model-pill"]').trigger("click");
  }
}
async function pickModel(id: string, w = wrapper) {
  await openModelMenu(w);
  await w.get(`[data-testid="nt-model-list"] [data-model-id="${id}"]`).trigger("click");
}
async function pickEffort(id: string, w = wrapper) {
  await openModelMenu(w);
  await w.get(`[data-testid="nt-effort-group"] [data-effort-id="${id}"]`).trigger("click");
}
async function openPermMenu(w = wrapper) {
  if (!w.find('[data-testid="nt-perm-pop"]').exists()) {
    await w.get('[data-testid="nt-perm-pill"]').trigger("click");
  }
}
async function start() { await wrapper.get(".nt-btn-launch").trigger("click"); await flushPromises(); }

const project: NewTaskProject = { path: "/project", label: "Sample", source: "workspace", pinned: false };

it("forces local model discovery from the model popover", async () => {
  await form();
  await openModelMenu();
  api.options.mockClear();
  await wrapper.get(".nt-refresh-options").trigger("click");
  await flushPromises();
  expect(api.options.mock.calls).toEqual([["codex", true]]);
});

it("shares host init, shows local projects and options before v7 resolves, and closes a late stream", async () => {
  let finish!: (client: DesktopV7Client) => void;
  vi.mocked(connectDesktopV7).mockReturnValueOnce(new Promise((resolve) => { finish = resolve; }));
  api.init.mockResolvedValueOnce({ theme: "light", lang: "en", permissionPrompt: "agent-default", popupSubmitKey: "enter" });
  vi.mocked(newTaskProjects).mockResolvedValueOnce([project]);
  vi.mocked(newTaskProjectsRefreshed).mockResolvedValueOnce([project]);
  const sharedInit = newTaskInit();
  const win = mount(NewTaskForm, { props: { init: sharedInit }, global: { plugins: [i18n] } });
  try {
    await flushPromises();
    expect(api.init).toHaveBeenCalledOnce();
    expect(api.options).toHaveBeenCalledWith("codex");
    expect(win.get('[data-testid="nt-project-name"]').text()).toBe(project.label);
    expect(win.get('[data-testid="nt-project-path"]').text()).toBe(project.path);
    expect(win.find(".nt-empty-title").exists()).toBe(false);
    await openModelMenu(win);
    expect(win.find('[data-testid="nt-model-list"]').exists()).toBe(true);
  } finally {
    win.unmount();
  }
  const close = vi.fn();
  const onEvent = vi.fn();
  finish({ close, onEvent, send: vi.fn(), uploadFiles: vi.fn() });
  await flushPromises();
  expect(close).toHaveBeenCalledOnce();
  expect(onEvent).not.toHaveBeenCalled();
});

it("keeps a newer local project and typed draft when an older remote goto finishes connecting", async () => {
  let connect!: (value: null) => void;
  vi.mocked(connectDesktopV7).mockReturnValueOnce(new Promise((resolve) => { connect = resolve; }));
  const local = { ...project, path: "/second", label: "Second" };
  vi.mocked(newTaskProjects).mockResolvedValueOnce([project]).mockResolvedValueOnce([project, local]);
  vi.mocked(newTaskProjectsRefreshed).mockResolvedValueOnce([project]);
  const w = mount(NewTaskForm, { global: { plugins: [i18n] } });
  wrapper = w;
  await flushPromises();
  const stale = w.vm.applyPreselect("remote-workspace", null, "studio");
  await flushPromises();
  await w.vm.applyPreselect(local.path, null, "local");
  await w.get("textarea").setValue("Keep this draft");
  connect(null);
  await stale;
  await flushPromises();
  expect(w.get('[data-testid="nt-project-path"]').text()).toBe(local.path);
  expect(w.get<HTMLTextAreaElement>("textarea").element.value).toBe("Keep this draft");
  await w.get('[data-testid="nt-change-project"]').trigger("click");
  expect(w.find('[data-project-path="remote-workspace"]').exists()).toBe(false);
});

it("finishes startup for the active local goto without waiting for the initial remote connection", async () => {
  let connect!: (value: null) => void;
  vi.mocked(connectDesktopV7).mockReturnValueOnce(new Promise((resolve) => { connect = resolve; }));
  vi.mocked(newTaskProjects).mockResolvedValueOnce([project]);
  vi.mocked(newTaskProjectsRefreshed).mockResolvedValueOnce([project]);
  const w = mount(NewTaskForm, { props: { initialHost: "studio" }, global: { plugins: [i18n] } });
  wrapper = w;
  await flushPromises();
  expect(w.find(".nt-spinner").exists()).toBe(true);
  await w.vm.applyPreselect(project.path, null, "local");
  await flushPromises();
  expect(w.get('[data-testid="nt-project-path"]').text()).toBe(project.path);
  await w.get("textarea").setValue("Active");
  connect(null);
  await flushPromises();
  expect(w.get<HTMLTextAreaElement>("textarea").element.value).toBe("Active");
});

it("stays in loading through an empty workspace cache until the cold scan returns", async () => {
  let finish!: (list: NewTaskProject[]) => void;
  vi.mocked(newTaskProjects).mockResolvedValueOnce([]);
  vi.mocked(newTaskProjectsRefreshed).mockReturnValueOnce(new Promise((resolve) => { finish = resolve; }));
  wrapper = mount(NewTaskForm, { global: { plugins: [i18n] } });
  await flushPromises();
  expect(wrapper.find(".nt-spinner").exists()).toBe(true);
  expect(wrapper.find(".nt-empty-title, .ntc-composer-dock").exists()).toBe(false);
  finish([project]);
  await flushPromises();
  expect(wrapper.get('[data-testid="nt-project-path"]').text()).toBe("/project");
  expect(wrapper.find(".nt-empty-title").exists()).toBe(false);
});

it("submits model, effort and Fast together and remembers only model and effort after a failure", async () => {
  api.launch.mockRejectedValue(new Error("speedUnavailable")); await form();
  await pickModel("fast"); await pickEffort("high");
  await wrapper.get(".nt-fast").trigger("click"); await start();
  expect(api.launch.mock.calls[0][0]).toMatchObject({ model: "fast", effort: "high", speed: "fast" });
  expect(wrapper.get(".nt-error").text()).toContain("selected speed is unavailable");
  wrapper.unmount(); await form();
  await openModelMenu();
  expect(wrapper.get('[data-testid="nt-model-list"] .selected').attributes("data-model-id")).toBe("fast");
  expect(wrapper.get('[data-testid="nt-effort-group"] .selected').attributes("data-effort-id")).toBe("high");
  expect(wrapper.get(".nt-fast").attributes("aria-checked")).toBe("false");
});

it("sends explicit standard speed by default and keeps retry identity until a choice changes", async () => {
  api.launch.mockRejectedValue(new Error("unknown")); await form(); await start();
  const first = api.launch.mock.calls[0][0]; expect(first.speed).toBe("standard");
  await start(); expect(api.launch.mock.calls[1][0].operationId).toBe(first.operationId);
  await pickModel("fast"); await start();
  const modelChange = api.launch.mock.calls[2][0].operationId; expect(modelChange).not.toBe(first.operationId);
  await openModelMenu();
  await wrapper.get(".nt-fast").trigger("click"); await start();
  expect(api.launch.mock.calls[3][0].operationId).not.toBe(modelChange);
});

it("resets Fast when choosing an unsupported model and shows the reset reason", async () => {
  await form(); await pickModel("fast");
  await wrapper.get(".nt-fast").trigger("click"); await pickModel("slow");
  expect(wrapper.get(".nt-fast").attributes("disabled")).toBeDefined();
  expect(wrapper.get("[data-testid=nt-fast-reset]").text()).toContain("turned off");
  await start(); expect(api.launch.mock.calls[0][0]).toMatchObject({ model: "slow", speed: "standard", effort: null });
});

it("clears the search when a refreshed catalog shrinks below the search threshold", async () => {
  const offered = options();
  offered.models = Array.from({ length: 13 }, (_, i) => ({ id: `id-${i}`, label: `Choice ${i}`, efforts: [] }));
  api.options.mockResolvedValue(offered);
  await form();
  await openModelMenu();
  const search = "[data-testid=nt-model-search]";
  await wrapper.get(search).setValue("id-12");
  expect(wrapper.find('[data-model-id="id-0"]').exists()).toBe(false);

  api.options.mockResolvedValueOnce({ ...offered, models: offered.models.slice(0, 12) });
  await wrapper.get(".nt-refresh-options").trigger("click");
  await flushPromises();
  expect(wrapper.find(search).exists()).toBe(false);
  expect(wrapper.findAll('[data-model-id^="id-"]')).toHaveLength(12);

  await wrapper.get(".nt-refresh-options").trigger("click");
  await flushPromises();
  expect((wrapper.get(search).element as HTMLInputElement).value).toBe("");
  expect(wrapper.findAll('[data-model-id^="id-"]')).toHaveLength(13);
});

it("offers searchable model names and IDs on a long list", async () => {
  const offered = options();
  offered.models.push(...Array.from({ length: 14 }, (_, i) => ({ id: `extra-${i}`, label: `Choice ${i}`, efforts: [] })));
  api.options.mockResolvedValue(offered); await form();
  await openModelMenu();
  await wrapper.get("[data-testid=nt-model-search]").setValue("extra-13");
  expect(
    wrapper.findAll('[data-testid="nt-model-list"] .ntc-pop-item').map((o) => o.attributes("data-model-id")),
  ).toEqual(["", "extra-13"]);
  await pickModel("extra-13");
  expect(wrapper.find('[data-testid="nt-effort-group"]').exists()).toBe(false);
});

it("offers models and efforts on the other Agents and omits a separate speed", async () => {
  await form(); await wrapper.findAll(".nt-agent")[1].trigger("click"); await flushPromises();
  await openModelMenu();
  expect(wrapper.find(".nt-fast").exists()).toBe(false);
  await pickModel("fast"); await pickEffort("high");
  await start(); expect(api.launch.mock.calls[0][0]).toMatchObject({ kind: "claude", model: "fast", effort: "high" });
  expect(api.launch.mock.calls[0][0].speed).toBeUndefined();
});

it("retries a pre-upgrade request with its original receipt and inherited speed even when speed controls are now offered", async () => {
  const id = "10000000-0000-4000-8000-000000000001";
  localStorage.setItem("codex-desktop-pending-create", JSON.stringify({ key: JSON.stringify(["/project", "Task", "agent-default", null]), id }));
  api.launch.mockRejectedValue(new Error("historical unknown"));
  await form();
  expect(wrapper.get("[data-testid=nt-legacy-retry]").text()).toContain("original speed");
  await start(); await start();
  for (const [payload] of api.launch.mock.calls) {
    expect(payload.operationId).toBe(id); expect(payload.speed).toBeUndefined();
  }
});

it("keeps another Agent's unresolved create receipt when a different task succeeds", async () => {
  api.launch.mockRejectedValue(new Error("unknown")); await form(); await start();
  const receipt = localStorage.getItem("codex-desktop-pending-create");
  await wrapper.findAll(".nt-agent")[1].trigger("click"); await flushPromises();
  api.launch.mockResolvedValue(undefined); await start();
  expect(localStorage.getItem("codex-desktop-pending-create")).toBe(receipt);
});

it("remembers permission choice per Agent under ask mode and leaves never-chosen Agents unselected", async () => {
  api.init.mockResolvedValue({ popupSubmitKey: "cmdEnter", permissionPrompt: "ask" });
  await form();
  const submit = () => wrapper.get(".nt-btn-launch");
  expect(submit().attributes("disabled")).toBeDefined();

  // Pick YOLO for Codex and submit (even a failed start saves the choice).
  await openPermMenu();
  await wrapper.get('[data-permission="yolo"]').trigger("click");
  api.launch.mockRejectedValueOnce(new Error("network"));
  await start();
  expect(localStorage.getItem("askhuman.task.permission.codex")).toBe("yolo");

  // Switching to Claude (never submitted) leaves permission unselected.
  await wrapper.findAll(".nt-agent")[1].trigger("click");
  await flushPromises();
  expect(submit().attributes("disabled")).toBeDefined();

  // Pick Agent default for Claude without submitting, then switch away: not persisted.
  await openPermMenu();
  await wrapper.get('[data-permission="agent-default"]').trigger("click");
  await wrapper.findAll(".nt-agent")[0].trigger("click");
  await flushPromises();
  expect(localStorage.getItem("askhuman.task.permission.claude")).toBeNull();
  // Codex restores YOLO and can submit immediately.
  expect(submit().attributes("disabled")).toBeUndefined();
  api.launch.mockResolvedValueOnce(undefined);
  await start();
  expect(api.launch.mock.calls[api.launch.mock.calls.length - 1][0]).toMatchObject({ kind: "codex", permission: "yolo" });

  // Reopening under fixed mode keeps the saved ask-mode preference intact.
  api.init.mockResolvedValue({ popupSubmitKey: "cmdEnter", permissionPrompt: "agent-default" });
  wrapper.unmount();
  await form();
  await start();
  expect(localStorage.getItem("askhuman.task.permission.codex")).toBe("yolo");
});

it("toggles local workspace pins in ProjectPalette, reconciling canonical todo paths and ignoring stale refreshes", async () => {
  const initial: NewTaskProject[] = [
    { path: "/work/pinned", label: "Pinned", pinned: true, source: "workspace" },
    { path: "/link/todo-only", label: "TodoOnly", pinned: false, source: "todos" },
  ];
  const afterUnpin: NewTaskProject[] = [
    { path: "/work/pinned", label: "Pinned", pinned: false, source: "workspace" },
    { path: "/link/todo-only", label: "TodoOnly", pinned: false, source: "todos" },
  ];
  const afterPinTodo: NewTaskProject[] = [
    { path: "/real/todo-only", label: "TodoOnly", pinned: true, source: "workspace" },
    { path: "/work/pinned", label: "Pinned", pinned: false, source: "workspace" },
  ];
  vi.mocked(agentTaskWorkspaceAdd).mockReset().mockResolvedValue({
    path: "/real/todo-only",
    label: "TodoOnly",
    lastUsedAt: 1,
    agents: [],
    pinned: false,
    hidden: false,
  });
  vi.mocked(agentTaskWorkspacePin).mockReset().mockResolvedValue(undefined);
  let resolveSlowRefresh!: (list: NewTaskProject[]) => void;
  vi.mocked(newTaskProjects)
    .mockReset()
    .mockResolvedValueOnce(initial)
    .mockResolvedValueOnce(afterUnpin)
    .mockResolvedValueOnce(afterPinTodo);
  vi.mocked(newTaskProjectsRefreshed)
    .mockReset()
    .mockReturnValueOnce(new Promise((resolve) => { resolveSlowRefresh = resolve; }));

  wrapper = mount(NewTaskForm, {
    props: { requireProjectPick: true },
    global: { plugins: [i18n] },
  });
  await flushPromises();

  // Unpin an indexed workspace while a background refresh is still in flight.
  await wrapper.get('[data-pin-path="/work/pinned"]').trigger("click");
  await flushPromises();
  expect(agentTaskWorkspacePin).toHaveBeenNthCalledWith(1, "/work/pinned", false);
  expect(wrapper.find('[data-testid="nt-project-palette"]').exists()).toBe(true);
  expect(wrapper.get('[data-pin-path="/work/pinned"]').attributes("aria-pressed")).toBe("false");

  // Stale background refresh resolving later must NOT overwrite the newer unpinned state.
  resolveSlowRefresh(initial);
  await flushPromises();
  expect(wrapper.get('[data-pin-path="/work/pinned"]').attributes("aria-pressed")).toBe("false");

  // Pinning a todo-only symlink entry adds/unhides it first and pins the returned canonical path.
  await wrapper.get('[data-pin-path="/link/todo-only"]').trigger("click");
  await flushPromises();
  expect(agentTaskWorkspaceAdd).toHaveBeenCalledWith("/link/todo-only");
  expect(agentTaskWorkspacePin).toHaveBeenNthCalledWith(2, "/real/todo-only", true);
  expect(wrapper.get('[data-pin-path="/real/todo-only"]').attributes("aria-pressed")).toBe("true");
  expect(wrapper.find('[data-project-path="/link/todo-only"]').exists()).toBe(false);
});

it("shows 3 todos by default with localized pill badges, expands on demand, and puts ready Agents first", async () => {
  const manyTodos = Array.from({ length: 5 }, (_, idx) => ({
    id: `t-${idx + 1}`,
    text: `Todo item ${idx + 1}`,
    createdAtMs: idx + 1,
  }));
  vi.mocked(todosList).mockResolvedValueOnce(manyTodos);
  vi.mocked(agentTaskReadiness).mockResolvedValueOnce([
    { kind: "claude", label: "Claude Code", command: "claude", executable: null, version: null, diagnostics: [], ready: false, binaryReady: false, integrationReady: false, lifecycleReady: false, integrationMode: "mcp", launchSupported: true },
    { kind: "codex", label: "Codex", command: "codex", executable: null, version: null, diagnostics: [], ready: true, binaryReady: true, integrationReady: true, lifecycleReady: true, integrationMode: "mcp", launchSupported: true },
    { kind: "pi", label: "Pi", command: "pi", executable: null, version: null, diagnostics: [], ready: false, binaryReady: false, integrationReady: false, lifecycleReady: false, integrationMode: "cli", launchSupported: true },
    { kind: "grok", label: "Grok", command: "grok", executable: null, version: null, diagnostics: [], ready: true, binaryReady: true, integrationReady: true, lifecycleReady: true, integrationMode: "mcp", launchSupported: true },
  ]);

  i18n.global.locale.value = "zh";
  wrapper = mount(NewTaskForm, {
    props: { lockProject: "/project" },
    global: { plugins: [i18n] },
  });
  await flushPromises();

  // Ready Agents appear before unavailable ones while preserving relative order inside each group.
  expect(wrapper.findAll(".nt-agent").map((el) => el.attributes("data-agent-kind"))).toEqual([
    "codex",
    "grok",
    "claude",
    "pi",
  ]);

  // Only the first 3 todos render initially, using the concise localized Chinese pill label.
  expect(wrapper.findAll(".ntc-todo-item")).toHaveLength(3);
  expect(wrapper.get(".ntc-todo-badge").text()).toBe("待办");
  expect(wrapper.get('[data-testid="nt-todos-expand"]').text()).toContain("2");

  // Expanding shows all 5 todos and exposes the collapse button; collapsing returns to 3.
  await wrapper.get('[data-testid="nt-todos-expand"]').trigger("click");
  expect(wrapper.findAll(".ntc-todo-item")).toHaveLength(5);
  await wrapper.get('[data-testid="nt-todos-collapse"]').trigger("click");
  expect(wrapper.findAll(".ntc-todo-item")).toHaveLength(3);

  // Preselecting a todo beyond index 3 auto-expands so the highlighted todo is immediately visible.
  vi.mocked(todosList).mockResolvedValueOnce(manyTodos);
  wrapper.unmount();
  i18n.global.locale.value = "en";
  wrapper = mount(NewTaskForm, {
    props: { lockProject: "/project", initialTodo: "t-5" },
    global: { plugins: [i18n] },
  });
  await flushPromises();
  expect(wrapper.findAll(".ntc-todo-item")).toHaveLength(5);
  expect(wrapper.get(".ntc-todo-badge").text()).toBe("TODO");
  expect(wrapper.get('[data-todo-id="t-5"]').classes()).toContain("selected");
});
