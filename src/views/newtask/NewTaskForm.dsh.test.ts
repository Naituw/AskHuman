// The New Task form with a DeepSeek Harness task: it is created in a host that is already running
// (or, failing that, by `dsh web` in a terminal), so the form says which, offers the models the host
// lists, and keeps one operation ID for a retry so a task that may exist is not created twice
// (docs/specs/deepseek-harness-integration.md §6.8).
import { mount, flushPromises, type VueWrapper } from "@vue/test-utils";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import NewTaskForm from "./NewTaskForm.vue";
import { i18n } from "../../i18n";
import type { NewTaskOptions } from "../../lib/types";

const api = vi.hoisted(() => ({
  launch: vi.fn(),
  options: vi.fn(),
  route: vi.fn(),
  init: vi.fn(),
}));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn(async () => vi.fn()) }));
vi.mock("../../lib/ipc", () => ({
  agentTaskReadiness: vi.fn(async () => [
    {
      kind: "dsh",
      label: "DeepSeek Harness",
      ready: false,
      binaryReady: false,
      integrationReady: true,
      lifecycleReady: true,
      integrationMode: "cli",
      executable: null,
      launchSupported: true,
    },
  ]),
  agentTaskWorkspaceAdd: vi.fn(async () => ({})),
  agentTaskWorkspacePin: vi.fn(async () => undefined),
  codexLaunchStatus: vi.fn(async () => null),
  cursorLaunchStatus: vi.fn(async () => null),
  antigravityLaunchStatus: vi.fn(async () => null),
  dshLaunchStatus: api.route,
  newTaskOptions: api.options,
  newTaskInit: api.init,
  newTaskLaunch: api.launch,
  newTaskSkills: vi.fn(async () => ({ skills: [], deliveryMode: "guidedAll", truncated: false })),
  newTaskProjects: vi.fn(async () => []),
  newTaskProjectsRefreshed: vi.fn(async () => []),
  openPath: vi.fn(),
  openSettings: vi.fn(),
  projectKeyOf: vi.fn(async () => "/project"),
  todosList: vi.fn(async () => []),
}));

/** The models a connected host lists, `group/model`, one with an effort row. */
function options(): NewTaskOptions {
  return {
    speedControl: false,
    maxControl: false,
    listed: true,
    models: [
      { id: "deepseek/chat", label: "DeepSeek Chat", efforts: [] },
      { id: "deepseek/reasoner", label: "DeepSeek Reasoner", efforts: ["high"], defaultEffort: "high" },
    ],
    default: { label: "DeepSeek Chat", efforts: [] },
  };
}

function route(patch: Record<string, unknown> = {}) {
  return {
    preference: "desktop",
    target: "desktop",
    desktopAvailable: true,
    terminalAvailable: false,
    desktopReason: null,
    terminalReason: "cliNotDetected",
    integrated: true,
    hosts: [],
    ...patch,
  };
}

let wrapper: VueWrapper;
beforeEach(() => {
  localStorage.clear();
  api.launch.mockReset().mockResolvedValue(undefined);
  api.options.mockReset().mockResolvedValue(options());
  api.route.mockReset().mockResolvedValue(route());
  api.init.mockReset().mockResolvedValue({ popupSubmitKey: "cmdEnter", permissionPrompt: "ask" });
  i18n.global.locale.value = "en";
});
afterEach(() => wrapper?.unmount());

async function mountForm() {
  wrapper = mount(NewTaskForm, { props: { lockProject: "/project" }, global: { plugins: [i18n] } });
  await flushPromises();
}
async function form() {
  await mountForm();
  await wrapper.get(".nt-agent").trigger("click");
  await flushPromises();
  await wrapper.get("textarea").setValue("Task");
}
const launchButton = () => wrapper.get(".nt-btn-launch");
async function start() {
  await launchButton().trigger("click");
  await flushPromises();
}
async function openPermMenu() {
  if (!wrapper.find('[data-testid="nt-perm-pop"]').exists()) {
    await wrapper.get('[data-testid="nt-perm-pill"]').trigger("click");
  }
}
/** Picks one of the two permission options offered in the permission popover under ask mode. */
async function choosePermission(label: "Agent default" | "YOLO") {
  await openPermMenu();
  const choice = wrapper.findAll(".nt-choice").find((item) => item.text().includes(label));
  expect(choice, label).toBeDefined();
  await choice!.trigger("click");
}
async function pickModel(id: string) {
  await wrapper.get('[data-testid="nt-model-pill"]').trigger("click");
  await wrapper.get(`[data-testid="nt-model-list"] [data-model-id="${id}"]`).trigger("click");
}

it("lists DeepSeek Harness with the route it will use, selectable although dsh is not on the PATH", async () => {
  await mountForm();
  const row = wrapper.get(".nt-agent");
  expect(row.classes()).not.toContain("disabled");
  expect(row.text()).toContain("DeepSeek Harness");
  expect(row.attributes("title")).toContain("New tasks will use the connected DeepSeek Harness");
});

it("names dsh web as the route when no host is connected", async () => {
  api.route.mockResolvedValue(
    route({ preference: "desktop", target: "terminal", desktopAvailable: false, terminalAvailable: true, desktopReason: "noHost", terminalReason: null }),
  );
  await form();
  expect(wrapper.get(".nt-agent").attributes("title")).toContain("New tasks will use dsh web in a terminal");
});

it("asks for the permission like the other Agents and says what the choices mean for it", async () => {
  await form();
  await openPermMenu();
  expect(wrapper.get('[data-testid="nt-perm-pop"]').text()).toContain("Agent default");
  expect(wrapper.get('[data-testid="nt-perm-pop"]').text()).toContain("YOLO");
  expect(wrapper.get("[data-testid=nt-dsh-permission-hint]").text()).toContain("danger-full-access");
  // Nothing is preselected: the task waits for the user's choice.
  expect(launchButton().attributes("disabled")).toBeDefined();
  await choosePermission("Agent default");
  expect(launchButton().attributes("disabled")).toBeUndefined();
});

it("starts the task with the model the host lists", async () => {
  await form();
  await pickModel("deepseek/chat");
  await choosePermission("Agent default");
  await start();
  expect(api.launch).toHaveBeenCalledTimes(1);
  expect(api.launch.mock.calls[0][0]).toMatchObject({
    kind: "dsh",
    workspace: "/project",
    task: "Task",
    permission: "agent-default",
    model: "deepseek/chat",
  });
  expect(wrapper.emitted("launched")).toHaveLength(1);
});

it("starts a YOLO task with the YOLO permission", async () => {
  await form();
  await choosePermission("YOLO");
  await start();
  expect(api.launch.mock.calls[0][0]).toMatchObject({ kind: "dsh", permission: "yolo" });
});

it("shows why it cannot start, instead of the CLI's conditions, and cannot be picked", async () => {
  api.route.mockResolvedValue(
    route({ target: null, desktopAvailable: false, desktopReason: "noHost", terminalReason: "cliNotDetected" }),
  );
  await mountForm();
  const row = wrapper.get(".nt-agent");
  expect(row.classes()).toContain("disabled");
  expect(wrapper.get('[data-testid="nt-unready-alert"]').text()).toContain("no DeepSeek Harness is connected to AskHuman");
  expect(wrapper.get('[data-testid="nt-unready-alert"]').text()).toContain("the dsh command was not detected");
  expect(wrapper.find(".nt-issue").exists()).toBe(false);
  await row.trigger("click");
  await flushPromises();
  expect(wrapper.find('[data-testid="nt-model-pill"]').exists()).toBe(false);
});

it("keeps one operation ID for a retry, so a task that may exist is not created twice", async () => {
  api.launch.mockRejectedValue(new Error("The task may have been created"));
  await form();
  await choosePermission("Agent default");
  await start();
  const id = api.launch.mock.calls[0][0].operationId;
  expect(localStorage.getItem("dsh-desktop-pending-create")).toContain(id);
  expect(wrapper.get("textarea").element.value).toBe("Task");
  expect(wrapper.emitted("launched")).toBeUndefined();

  await start();
  expect(api.launch.mock.calls[1][0].operationId).toBe(id);

  api.launch.mockResolvedValue(undefined);
  await start();
  expect(api.launch.mock.calls[2][0].operationId).toBe(id);
  expect(wrapper.emitted("launched")).toHaveLength(1);
  expect(localStorage.getItem("dsh-desktop-pending-create")).toBeNull();
});

it("does not reuse the ID once the task changed", async () => {
  api.launch.mockRejectedValue(new Error("No task was submitted"));
  await form();
  await choosePermission("Agent default");
  await start();
  const first = api.launch.mock.calls[0][0].operationId;
  await wrapper.get("textarea").setValue("Another task");
  await start();
  expect(api.launch.mock.calls[1][0].operationId).not.toBe(first);
});
