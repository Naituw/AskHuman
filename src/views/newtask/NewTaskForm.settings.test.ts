import { mount, flushPromises, type VueWrapper } from "@vue/test-utils";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import NewTaskForm from "./NewTaskForm.vue";
import NewTaskView from "../NewTaskView.vue";
import { connectDesktopV7, type DesktopV7Client } from "../../lib/desktopV7";
import { newTaskProjects, newTaskProjectsRefreshed } from "../../lib/ipc";
import { i18n } from "../../i18n";
import type { NewTaskOptions, NewTaskProject } from "../../lib/types";

const api = vi.hoisted(() => ({ launch: vi.fn(), options: vi.fn(), init: vi.fn() }));
vi.mock("../../lib/desktopV7", () => ({ connectDesktopV7: vi.fn(async () => null) }));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn(async () => vi.fn()) }));
vi.mock("../../lib/ipc", () => ({
  agentTaskReadiness: vi.fn(async () => ["codex", "claude", "pi"].map(kind => ({ kind, label: kind, ready: true, binaryReady: true, integrationReady: true, lifecycleReady: true, integrationMode: "mcp", launchSupported: true }))),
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
async function start() { await wrapper.get(".nt-btn-launch").trigger("click"); await flushPromises(); }

const project: NewTaskProject = { path: "/project", label: "Sample", source: "workspace", pinned: false };

it("shares window init, shows local projects and options before v7 resolves, and closes a late stream", async () => {
  let finish!: (client: DesktopV7Client) => void;
  vi.mocked(connectDesktopV7).mockReturnValueOnce(new Promise(resolve => { finish = resolve; }));
  api.init.mockResolvedValueOnce({ theme: "light", lang: "en", permissionPrompt: "agent-default", popupSubmitKey: "enter" });
  vi.mocked(newTaskProjects).mockResolvedValueOnce([project]);
  vi.mocked(newTaskProjectsRefreshed).mockResolvedValueOnce([project]);
  const win = mount(NewTaskView, { global: { plugins: [i18n] } });
  try {
    await flushPromises();
    expect(api.init).toHaveBeenCalledOnce();
    expect(api.options).toHaveBeenCalledWith("codex");
    const select = win.get<HTMLSelectElement>("#nt-project");
    expect(select.element.value).toBe(project.path);
    expect(select.element.disabled).toBe(false);
    expect(win.find(".nt-empty-title").exists()).toBe(false);
    expect(win.find("#nt-task-model").exists()).toBe(true);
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
  vi.mocked(connectDesktopV7).mockReturnValueOnce(new Promise(resolve => { connect = resolve; }));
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
  expect(w.get<HTMLSelectElement>("#nt-project").element.value).toBe(local.path);
  expect(w.get<HTMLTextAreaElement>("textarea").element.value).toBe("Keep this draft");
  expect(w.find('option[value="remote-workspace"]').exists()).toBe(false);
});

it("finishes startup for the active local goto without waiting for the initial remote connection", async () => {
  let connect!: (value: null) => void;
  vi.mocked(connectDesktopV7).mockReturnValueOnce(new Promise(resolve => { connect = resolve; }));
  vi.mocked(newTaskProjects).mockResolvedValueOnce([project]);
  vi.mocked(newTaskProjectsRefreshed).mockResolvedValueOnce([project]);
  const w = mount(NewTaskForm, { props: { initialHost: "studio" }, global: { plugins: [i18n] } });
  wrapper = w;
  await flushPromises();
  expect(w.find(".nt-spinner").exists()).toBe(true);
  await w.vm.applyPreselect(project.path, null, "local");
  await flushPromises();
  expect(w.get<HTMLSelectElement>("#nt-project").element.value).toBe(project.path);
  await w.get("textarea").setValue("Active");
  connect(null);
  await flushPromises();
  expect(w.get<HTMLTextAreaElement>("textarea").element.value).toBe("Active");
});

it("stays in loading through an empty workspace cache until the cold scan returns", async () => {
  let finish!: (list: NewTaskProject[]) => void;
  vi.mocked(newTaskProjects).mockResolvedValueOnce([]);
  vi.mocked(newTaskProjectsRefreshed).mockReturnValueOnce(new Promise(resolve => { finish = resolve; }));
  wrapper = mount(NewTaskForm, { global: { plugins: [i18n] } });
  await flushPromises();
  expect(wrapper.find(".nt-spinner").exists()).toBe(true);
  expect(wrapper.find(".nt-empty-title, #nt-project, .nt-footer").exists()).toBe(false);
  finish([project]);
  await flushPromises();
  expect(wrapper.get<HTMLSelectElement>("#nt-project").element.value).toBe("/project");
  expect(wrapper.find(".nt-empty-title").exists()).toBe(false);
});

it("submits model, effort and Fast together and remembers only model and effort after a failure", async () => {
  api.launch.mockRejectedValue(new Error("speedUnavailable")); await form();
  await wrapper.get("#nt-task-model").setValue("fast"); await wrapper.get("#nt-task-effort").setValue("high");
  await wrapper.get(".nt-fast").trigger("click"); await start();
  expect(api.launch.mock.calls[0][0]).toMatchObject({ model: "fast", effort: "high", speed: "fast" });
  expect(wrapper.get(".nt-error").text()).toContain("selected speed is unavailable");
  wrapper.unmount(); await form();
  expect((wrapper.get("#nt-task-model").element as HTMLSelectElement).value).toBe("fast");
  expect((wrapper.get("#nt-task-effort").element as HTMLSelectElement).value).toBe("high");
  expect(wrapper.get(".nt-fast").attributes("aria-checked")).toBe("false");
});

it("sends explicit standard speed by default and keeps retry identity until a choice changes", async () => {
  api.launch.mockRejectedValue(new Error("unknown")); await form(); await start();
  const first = api.launch.mock.calls[0][0]; expect(first.speed).toBe("standard");
  await start(); expect(api.launch.mock.calls[1][0].operationId).toBe(first.operationId);
  await wrapper.get("#nt-task-model").setValue("fast"); await start();
  const modelChange = api.launch.mock.calls[2][0].operationId; expect(modelChange).not.toBe(first.operationId);
  await wrapper.get(".nt-fast").trigger("click"); await start();
  expect(api.launch.mock.calls[3][0].operationId).not.toBe(modelChange);
});

it("resets Fast when choosing an unsupported model and shows the reset reason", async () => {
  await form(); await wrapper.get("#nt-task-model").setValue("fast");
  await wrapper.get(".nt-fast").trigger("click"); await wrapper.get("#nt-task-model").setValue("slow");
  expect(wrapper.get(".nt-fast").attributes("disabled")).toBeDefined();
  expect(wrapper.get("[data-testid=nt-fast-reset]").text()).toContain("turned off");
  await start(); expect(api.launch.mock.calls[0][0]).toMatchObject({ model: "slow", speed: "standard", effort: null });
});

it("offers searchable model names and IDs on a long list", async () => {
  const offered = options();
  offered.models.push(...Array.from({ length: 14 }, (_, i) => ({ id: `extra-${i}`, label: `Choice ${i}`, efforts: [] })));
  api.options.mockResolvedValue(offered); await form();
  await wrapper.get("[data-testid=nt-model-search]").setValue("extra-13");
  expect(wrapper.findAll("#nt-task-model option").map(o => o.text())).toEqual(["Default", "Choice 13"]);
  await wrapper.get("#nt-task-model").setValue("extra-13");
  expect(wrapper.find("#nt-task-effort").exists()).toBe(false);
});

it("offers models and efforts on the other Agents and omits a separate speed", async () => {
  await form(); await wrapper.findAll(".nt-agent")[1].trigger("click"); await flushPromises();
  expect(wrapper.find(".nt-fast").exists()).toBe(false);
  await wrapper.get("#nt-task-model").setValue("fast"); await wrapper.get("#nt-task-effort").setValue("high");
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
  const choices = () => wrapper.findAll(".nt-choice:not(.nt-fast)");
  await choices()[1].trigger("click");
  api.launch.mockRejectedValueOnce(new Error("network"));
  await start();
  expect(localStorage.getItem("askhuman.task.permission.codex")).toBe("yolo");

  // Switching to Claude (never submitted) leaves permission unselected.
  await wrapper.findAll(".nt-agent")[1].trigger("click");
  await flushPromises();
  expect(submit().attributes("disabled")).toBeDefined();

  // Pick Agent default for Claude without submitting, then switch away: not persisted.
  await choices()[0].trigger("click");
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
