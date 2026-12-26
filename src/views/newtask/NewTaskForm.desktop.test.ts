import { mount, flushPromises, type VueWrapper } from "@vue/test-utils";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import NewTaskForm from "./NewTaskForm.vue";
import { i18n } from "../../i18n";
const api = vi.hoisted(() => ({
  launch: vi.fn(), status: vi.fn(), todos: vi.fn(), projectKey: vi.fn(), listen: vi.fn(),
}));
vi.mock("@tauri-apps/api/event", () => ({listen: api.listen}));
vi.mock("../../lib/ipc", () => ({
  agentTaskReadiness: vi.fn(async () => [
    {kind:"codex",label:"Codex",ready:false,binaryReady:false,integrationReady:true,lifecycleReady:false,integrationMode:"mcp",launchSupported:true},
    {kind:"grok",label:"Grok",ready:false,binaryReady:false,integrationReady:true,lifecycleReady:false,integrationMode:"cli",launchSupported:false},
  ]),
  agentTaskWorkspaceAdd: vi.fn(async () => ({})),
  agentTaskWorkspacePin: vi.fn(async () => undefined),
  codexLaunchStatus: api.status,
  cursorLaunchStatus: vi.fn(async () => null),
  antigravityLaunchStatus: vi.fn(async () => null),
  dshLaunchStatus: vi.fn(async () => null),
  newTaskInit: vi.fn(async () => ({popupSubmitKey:"cmdEnter",permissionPrompt:"agent-default"})),
  newTaskOptions: vi.fn(async () => ({ listed: false, models: [], default: { efforts: [] }, speedControl: false, maxControl: false })),
  newTaskLaunch: api.launch,
  newTaskSkills: vi.fn(async () => ({ skills: [], deliveryMode: "nativeMulti", truncated: false })),
  newTaskProjects: vi.fn(async () => []), newTaskProjectsRefreshed:vi.fn(async () => []),
  openPath:vi.fn(),openSettings:vi.fn(), projectKeyOf: api.projectKey, todosList: api.todos,
}));
let wrapper: VueWrapper;
beforeEach(() => {
  localStorage.clear();
  api.listen.mockReset().mockResolvedValue(vi.fn());
  api.projectKey.mockReset().mockResolvedValue("/project");
  api.todos.mockReset().mockResolvedValue([]);
  api.status.mockReset().mockResolvedValue({preference:"desktop",target:"desktop",desktopAvailable:true,terminalAvailable:false,integrated:true});
  api.launch.mockReset().mockResolvedValue(undefined);
  i18n.global.locale.value = "en";
});
afterEach(() => wrapper?.unmount());
async function form() {
  wrapper = mount(NewTaskForm,{props:{lockProject:"/project"},global:{plugins:[i18n]}});
  await flushPromises(); await wrapper.get(".nt-agent").trigger("click"); await wrapper.get("textarea").setValue("Task");
}
it("hides launch-unsupported families without hiding supported ones", async () => {
  await form();
  const agents = wrapper.findAll(".nt-agent");
  expect(agents).toHaveLength(1);
  expect(agents[0].text()).toContain("Codex");
  expect(wrapper.text()).not.toContain("Grok");
});
it("allows an App-only installation without a runtime selection step", async () => {
  await form();
  expect(wrapper.get(".nt-agent").classes()).not.toContain("disabled");
  expect(wrapper.get(".nt-agent").attributes("title")).toContain("New tasks will use Desktop App");
  expect(wrapper.find("#nt-target").exists()).toBe(false);
  await wrapper.get(".nt-btn-launch").trigger("click"); await flushPromises();
  expect(api.launch).toHaveBeenCalledTimes(1);
  expect(api.launch.mock.calls[0][0]).toMatchObject({kind:"codex",workspace:"/project",task:"Task"});
  expect(api.launch.mock.calls[0][0].launchTarget).toBeUndefined();
});
it("launches a project todo by link with the supplement and leaves the todo for the agent to claim", async () => {
  api.todos.mockResolvedValue([{ id: "t1", text: "Fix login", attachments: [{ name: "log.txt", path: "/tmp/log.txt" }] }]);
  await form();
  await wrapper.get(".nt-todo-tag").trigger("click");
  await wrapper.get("textarea").setValue("Check the logs");
  await wrapper.get(".nt-btn-launch").trigger("click");
  await flushPromises();
  expect(api.launch.mock.calls[0][0]).toMatchObject({
    task: "Please work on [Fix login](askhuman://todo/t1).\n\nCheck the logs",
    todoId: null, todoProject: null, todoAttachments: [],
  });
});
it("keeps the text and attachment snapshot if the launch project no longer owns the todo", async () => {
  const attachment = { id: "log", name: "log.txt", path: "/tmp/log.txt", sourcePath: "/tmp/log.txt", storage: "managed" };
  api.todos.mockResolvedValue([{ id: "t1", text: "Fix login", attachments: [attachment] }]);
  await form();
  await wrapper.get(".nt-todo-tag").trigger("click");
  await wrapper.get("textarea").setValue("Check the logs");
  api.projectKey.mockResolvedValue("/other");
  const refresh = api.listen.mock.calls.find(([event]) => event === "todos-updated")![1];
  refresh();
  await flushPromises();
  await wrapper.get(".nt-btn-launch").trigger("click");
  await flushPromises();
  expect(api.launch.mock.calls[0][0]).toMatchObject({
    task: "Fix login\n\nCheck the logs",
    todoId: "t1", todoProject: "/project", todoAttachments: [attachment],
  });
});
it("retains the operation ID across failed launches and a preference change", async () => {
  api.launch.mockRejectedValue(new Error("unknown outcome")); await form();
  await wrapper.get(".nt-btn-launch").trigger("click"); await flushPromises();
  const first = api.launch.mock.calls[0][0].operationId;
  api.status.mockResolvedValue({preference:"terminal",target:"terminal",desktopAvailable:true,terminalAvailable:true,integrated:true});
  window.dispatchEvent(new Event("focus")); await flushPromises();
  await wrapper.get(".nt-btn-launch").trigger("click"); await flushPromises();
  expect(api.launch.mock.calls[1][0].operationId).toBe(first);
  expect(wrapper.emitted("launched")).toBeUndefined();
});
it.each(["No task was submitted", "The chat was created, but no task was submitted", "Operation outcome is unknown"])("preserves the draft and retry identity after %s", async (error) => {
  api.launch.mockRejectedValue(new Error(error));
  await form();
  await wrapper.get(".nt-btn-launch").trigger("click"); await flushPromises();
  const id = api.launch.mock.calls[0][0].operationId;
  expect(wrapper.get("textarea").element.value).toBe("Task");
  expect(wrapper.emitted("launched")).toBeUndefined();
  expect(localStorage.getItem("codex-desktop-pending-create")).toContain(id);
  await wrapper.get(".nt-btn-launch").trigger("click"); await flushPromises();
  expect(api.launch.mock.calls[1][0].operationId).toBe(id);
  api.launch.mockResolvedValue(undefined);
  await wrapper.get(".nt-btn-launch").trigger("click"); await flushPromises();
  expect(wrapper.emitted("launched")).toHaveLength(1);
  expect(localStorage.getItem("codex-desktop-pending-create")).toBeNull();
});
it("keeps a pre-upgrade pending operation pinned to the original receipt", async () => {
  const id = "10000000-0000-4000-8000-000000000001";
  localStorage.setItem("codex-desktop-pending-create", JSON.stringify({key: JSON.stringify(["/project", "Task", "agent-default", null]), id}));
  api.launch.mockRejectedValue(new Error("historical unknown"));
  await form();
  await wrapper.get(".nt-btn-launch").trigger("click"); await flushPromises();
  expect(api.launch.mock.calls[0][0].operationId).toBe(id);
});
