import { flushPromises, mount, type VueWrapper } from "@vue/test-utils";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import NewTaskForm from "./NewTaskForm.vue";
import { i18n } from "../../i18n";
import { resetSessionMarksForTest } from "../../lib/sessionMarkStore";

const api = vi.hoisted(() => ({ launch: vi.fn(), codex: vi.fn(), marks: vi.fn() }));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn(async () => vi.fn()) }));
vi.mock("../../lib/ipc", () => ({
  agentTaskReadiness: vi.fn(async () =>
    ["codex", "claude"].map((kind) => ({ kind, label: kind, ready: true, binaryReady: true, integrationReady: true, lifecycleReady: true, integrationMode: "mcp", launchSupported: true })),
  ),
  agentTaskWorkspaceAdd: vi.fn(async () => ({})),
  agentTaskWorkspacePin: vi.fn(async () => undefined),
  codexLaunchStatus: api.codex,
  cursorLaunchStatus: vi.fn(async () => null),
  antigravityLaunchStatus: vi.fn(async () => null),
  dshLaunchStatus: vi.fn(async () => null),
  newTaskInit: vi.fn(async () => ({ popupSubmitKey: "cmdEnter", permissionPrompt: "agent-default" })),
  newTaskOptions: vi.fn(async () => ({ listed: false, models: [], default: { efforts: [] }, speedControl: false, maxControl: false })),
  newTaskLaunch: api.launch,
  newTaskSkills: vi.fn(async () => ({ skills: [], deliveryMode: "nativeMulti", truncated: false })),
  newTaskProjects: vi.fn(async () => []),
  newTaskProjectsRefreshed: vi.fn(async () => []),
  openPath: vi.fn(),
  openSettings: vi.fn(),
  projectKeyOf: vi.fn(async () => "/project"),
  todosList: vi.fn(async () => []),
  sessionMarksLoad: api.marks,
  sessionEditMark: vi.fn(),
}));

let wrapper: VueWrapper | undefined;
beforeEach(() => {
  localStorage.clear();
  resetSessionMarksForTest();
  i18n.global.locale.value = "en";
  api.launch.mockReset().mockResolvedValue(undefined);
  api.marks.mockReset().mockResolvedValue({});
  api.codex.mockReset().mockResolvedValue({ preference: "terminal", target: "terminal", desktopAvailable: false, terminalAvailable: true, integrated: true });
});
afterEach(() => {
  wrapper?.unmount();
  wrapper = undefined;
  resetSessionMarksForTest();
});

async function form(agent: "codex" | "claude") {
  wrapper = mount(NewTaskForm, { props: { lockProject: "/project" }, global: { plugins: [i18n] } });
  await flushPromises();
  const row = wrapper.findAll(".nt-agent").find((el) => el.text().includes(agent))!;
  await row.trigger("click");
  await flushPromises();
  await wrapper.get("textarea").setValue("Task");
}
async function start() {
  await wrapper!.get(".nt-btn-launch").trigger("click");
  await flushPromises();
}
async function openMarkMenu() {
  if (!wrapper!.find("[data-testid=nt-mark]").exists()) {
    await wrapper!.get("[data-testid=nt-mark-pill]").trigger("click");
  }
}
async function typeInto(selector: string, value: string) {
  const input = wrapper!.get(selector);
  (input.element as HTMLInputElement).value = value;
  await input.trigger("input");
}
const pill = () => wrapper!.find("[data-testid=nt-mark-pill]");
const popover = () => wrapper!.find("[data-testid=nt-mark]");

it("puts the mark that was made into the launch of a terminal task", async () => {
  await form("claude");
  expect(pill().exists()).toBe(true);
  await openMarkMenu();
  await typeInto("[data-testid=nt-mark] .smf-gly input", "f");
  await typeInto("[data-testid=nt-mark] .smf-lbl input", "前端");
  await wrapper!.get('[data-testid=nt-mark] .smf-color[aria-label="Blue"]').trigger("click");
  await start();
  expect(api.launch).toHaveBeenCalledTimes(1);
  expect(api.launch.mock.calls[0][0]).toMatchObject({ kind: "claude", mark: { glyph: "F", color: "blue", label: "前端" } });
});

it("launches without a mark key when none was made", async () => {
  await form("claude");
  await start();
  expect(api.launch.mock.calls[0][0]).not.toHaveProperty("mark");
});

it("is also offered for Codex when its tasks start in the terminal", async () => {
  await form("codex");
  expect(pill().exists()).toBe(true);
});

it("is not offered where the task has no launch to follow: the Desktop App", async () => {
  api.codex.mockResolvedValue({ preference: "desktop", target: "desktop", desktopAvailable: true, terminalAvailable: false, integrated: true });
  await form("codex");
  expect(pill().exists()).toBe(false);
  await start();
  expect(api.launch.mock.calls[0][0]).not.toHaveProperty("mark");
});

it("holds a launch back while the label cannot be a label", async () => {
  await form("claude");
  await openMarkMenu();
  await typeInto("[data-testid=nt-mark] .smf-lbl input", "far too long for a label");
  expect(popover().get('[role="alert"]').text()).toContain("8");
  expect(wrapper!.get(".nt-btn-launch").attributes("disabled")).toBeDefined();
  await typeInto("[data-testid=nt-mark] .smf-lbl input", "iOS发版");
  expect(popover().find('[role="alert"]').exists()).toBe(false);
  expect(wrapper!.get(".nt-btn-launch").attributes("disabled")).toBeUndefined();
});

it("starts the next task without the mark of the last one", async () => {
  await form("claude");
  await openMarkMenu();
  await typeInto("[data-testid=nt-mark] .smf-lbl input", "前端");
  await start();
  expect(api.launch.mock.calls[0][0]).toMatchObject({ mark: { label: "前端" } });
  // The form is ready for another task: the popover is closed and the mark is cleared.
  expect(popover().exists()).toBe(false);
  expect(pill().text()).toContain("Mark");
  await wrapper!.get("textarea").setValue("Another");
  await start();
  expect(api.launch.mock.calls[1][0]).not.toHaveProperty("mark");
});

it("keeps the mark while the launch has failed, so that it can be tried again", async () => {
  api.launch.mockRejectedValueOnce(new Error("boom"));
  await form("claude");
  await openMarkMenu();
  await typeInto("[data-testid=nt-mark] .smf-lbl input", "前端");
  await start();
  expect(wrapper!.text()).toContain("boom");
  await start();
  expect(api.launch.mock.calls[1][0]).toMatchObject({ mark: { label: "前端" } });
});
