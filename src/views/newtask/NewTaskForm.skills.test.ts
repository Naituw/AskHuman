import { flushPromises, mount, type VueWrapper } from "@vue/test-utils";
import { nextTick } from "vue";
import { afterAll, afterEach, beforeAll, beforeEach, expect, it, vi } from "vitest";
import { i18n } from "../../i18n";
import type { AgentKind, TaskSkillsResult, TodoEntry } from "../../lib/types";
import NewTaskForm from "./NewTaskForm.vue";

const api = vi.hoisted(() => ({
  init: vi.fn(),
  launch: vi.fn(),
  projects: vi.fn(async () => ["/project", "/other"].map((path) => ({
    path, label: path.slice(1), pinned: false, source: "workspace",
  }))),
  readiness: vi.fn(),
  skills: vi.fn(),
  todos: vi.fn(),
}));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn(async () => vi.fn()) }));
vi.mock("../../lib/ipc", () => ({
  agentTaskReadiness: api.readiness,
  agentTaskWorkspaceAdd: vi.fn(async () => ({})),
  agentTaskWorkspacePin: vi.fn(async () => undefined),
  codexLaunchStatus: vi.fn(async () => ({ preference: "desktop", target: "desktop", integrated: true })),
  cursorLaunchStatus: vi.fn(async () => null),
  antigravityLaunchStatus: vi.fn(async () => null),
  dshLaunchStatus: vi.fn(async () => null),
  newTaskInit: api.init,
  newTaskLaunch: api.launch,
  newTaskOptions: vi.fn(async () => ({
    listed: true, models: [{ id: "default", label: "Model", efforts: [] }],
    default: { efforts: [] }, speedControl: false, maxControl: false,
  })),
  newTaskSkills: api.skills,
  newTaskProjects: api.projects,
  newTaskProjectsRefreshed: api.projects,
  openPath: vi.fn(),
  openSettings: vi.fn(),
  projectKeyOf: vi.fn(async (path: string) => `${path}-key`),
  todosList: api.todos,
}));

const skills: TaskSkillsResult = {
  skills: [
    { name: "help", scope: "builtin" },
    { name: "review", scope: "user", displayName: "Inspect Changes", description: "Find issues in a diff." },
    { name: "report", scope: "plugin" },
    { name: "beta", scope: "project" },
    { name: "audit", scope: "project" },
  ],
  deliveryMode: "nativeMulti",
  truncated: false,
};

function agent(kind: AgentKind, label: string, ready = true, launchSupported = true) {
  return { kind, label, ready, binaryReady: ready, integrationReady: ready, lifecycleReady: ready,
    integrationMode: "mcp", launchSupported };
}
const agents = [agent("codex", "Codex"), agent("claude", "Claude")];
const lastAgentKey = "askhuman.task.last-agent";
const receiptKey = "codex-desktop-pending-create";

let wrapper: VueWrapper<InstanceType<typeof NewTaskForm>>;
beforeAll(() => {
  Object.defineProperty(HTMLElement.prototype, "scrollIntoView", { configurable: true, value: vi.fn() });
});
afterAll(() => { Reflect.deleteProperty(HTMLElement.prototype, "scrollIntoView"); });
beforeEach(() => {
  localStorage.clear();
  api.init.mockReset().mockResolvedValue({ popupSubmitKey: "enter", permissionPrompt: "agent-default" });
  api.launch.mockReset().mockResolvedValue(undefined);
  api.readiness.mockReset().mockResolvedValue(agents);
  api.skills.mockReset().mockResolvedValue(skills);
  api.todos.mockReset().mockResolvedValue([]);
  i18n.global.locale.value = "en";
});
afterEach(() => wrapper?.unmount());

async function form(props: { lockProject?: string; initialProject?: string; initialTodo?: string } = { lockProject: "/project" }) {
  wrapper = mount(NewTaskForm, { attachTo: document.body, props, global: { plugins: [i18n] } });
  await flushPromises();
}

const taskInput = () => wrapper.get("textarea").element;
const launch = () => wrapper.get<HTMLButtonElement>(".nt-btn-launch");
const picker = () => document.querySelector<HTMLElement>(".skill-picker");
const search = () => picker()?.querySelector<HTMLInputElement>("input");
const options = () => Array.from(picker()?.querySelectorAll<HTMLButtonElement>(".skill-option") ?? []);
const optionNames = () => options().map((item) => item.querySelector(".skill-name")?.textContent);
const chipNames = () => wrapper.findAll(".nt-skill-chip > span:first-child").map((chip) => chip.text());
const currentAgent = () => wrapper.find(".nt-agent.active .nt-agent-name");

async function input(text: string, caret = text.length, end = caret) {
  const textarea = taskInput();
  textarea.focus();
  textarea.value = text;
  textarea.setSelectionRange(caret, end);
  textarea.dispatchEvent(new InputEvent("input", { bubbles: true }));
  await nextTick();
}

async function key(key: string, target = taskInput() as HTMLElement, init: KeyboardEventInit = {}) {
  const event = new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true, ...init });
  target.dispatchEvent(event);
  await nextTick();
  return event;
}

async function openPicker() {
  await wrapper.get(".nt-add-skill").trigger("click");
}

async function pick(name: string) {
  const index = optionNames().indexOf(`/${name}`);
  expect(index).toBeGreaterThanOrEqual(0);
  options()[index].click();
  await nextTick();
}

async function submit() {
  await launch().trigger("click");
  await flushPromises();
}

it("places target summary and Agent strip above the bottom composer with inline pills", async () => {
  await form();
  expect(wrapper.find('[data-testid="nt-target-summary"]').exists()).toBe(true);
  expect(wrapper.find(".ntc-agent-strip").exists()).toBe(true);
  expect(wrapper.find('[data-testid="nt-model-pill"]').exists()).toBe(true);
  expect(wrapper.find('[data-testid="nt-perm-pill"]').exists()).toBe(true);
  expect(wrapper.find(".nt-add-skill").exists()).toBe(true);
});

it("remembers the submitted Agent, restores it on mount and keeps a ready manual choice on refresh", async () => {
  await form();
  expect(currentAgent().text()).toBe("Codex");
  await wrapper.findAll(".nt-agent")[1].trigger("click");
  await flushPromises();
  expect(localStorage.getItem(lastAgentKey)).toBeNull();
  await input("Task");
  await submit();
  expect(localStorage.getItem(lastAgentKey)).toBe("claude");
  wrapper.unmount();

  await form();
  expect(currentAgent().text()).toBe("Claude");
  await wrapper.findAll(".nt-agent")[0].trigger("click");
  window.dispatchEvent(new Event("focus"));
  await flushPromises();
  expect(currentAgent().text()).toBe("Codex");
});

it.each(["unready", "unsupported", "missing"])("falls back to the first available Agent when the last choice is %s", async (status) => {
  localStorage.setItem(lastAgentKey, "claude");
  api.readiness.mockResolvedValue([
    ...(status === "missing" ? [] : [agent("claude", "Claude", status !== "unready", status !== "unsupported")]),
    agents[0],
  ]);
  await form();
  expect(currentAgent().text()).toBe("Codex");
});

it("leaves Agent unselected if none is available", async () => {
  api.readiness.mockResolvedValue([agent("claude", "Claude", false)]);
  await form();
  expect(currentAgent().exists()).toBe(false);
  expect(wrapper.find(".nt-add-skill").exists()).toBe(false);
  expect(api.skills).not.toHaveBeenCalled();
});

it("filters at the caret and uses arrows and Enter to add a chip without submitting", async () => {
  await form();
  const start = "🧪 Before ".length;
  await input("🧪 Before /re after", start + 3);
  expect(optionNames()).toEqual(["/review", "/report"]);
  expect(search()).toBeNull();
  expect(document.activeElement).toBe(taskInput());
  await key("ArrowDown");
  expect(picker()?.querySelector(".highlighted")?.textContent).toBe("/report");
  await key("ArrowUp");
  expect(taskInput().getAttribute("aria-activedescendant")).toBe(options()[0].id);
  expect((await key("Enter")).defaultPrevented).toBe(true);
  await flushPromises();
  expect(api.launch).not.toHaveBeenCalled();
  expect(chipNames()).toEqual(["/review"]);
  expect(taskInput().value).toBe("🧪 Before  after");
  expect(taskInput().selectionStart).toBe(start);
  expect(taskInput().selectionEnd).toBe(start);
  expect(document.activeElement).toBe(taskInput());
  expect(picker()).toBeNull();
});

it("dismisses with Escape, updates the filter as the token changes and supports Tab selection", async () => {
  await form();
  await input("/r");
  expect((await key("Escape")).defaultPrevented).toBe(true);
  expect(picker()).toBeNull();
  expect(taskInput().value).toBe("/r");
  await wrapper.get("textarea").trigger("select");
  expect(picker()).toBeNull();
  await input("/repo");
  expect(optionNames()).toEqual(["/report"]);
  expect((await key("Tab")).defaultPrevented).toBe(true);
  expect(chipNames()).toEqual(["/report"]);
  expect(taskInput().value).toBe("");
});

it("ignores paths, noncollapsed selections, active composition and legacy IME keystrokes", async () => {
  await form();
  for (const text of ["src/Foo.vue", "https://example.com"]) {
    await input(text);
    expect(picker()).toBeNull();
  }
  await input("/review", 2, 7);
  expect(picker()).toBeNull();

  await wrapper.get("textarea").trigger("compositionstart");
  await input("/rev");
  expect(picker()).toBeNull();
  expect((await key("Enter", taskInput(), { isComposing: true })).defaultPrevented).toBe(false);
  await wrapper.get("textarea").trigger("compositionend");
  expect(optionNames()).toEqual(["/review"]);
  expect((await key("Enter", taskInput(), { keyCode: 229 })).defaultPrevented).toBe(false);
  expect(chipNames()).toEqual([]);
  await key("Escape");
  await key("Process", taskInput(), { keyCode: 229 });
  await input("/repo");
  expect(picker()).toBeNull();
  expect(api.launch).not.toHaveBeenCalled();
});

it("searches the teleported catalog in grouped order and keeps the task text while picking and refreshing", async () => {
  await form();
  await input("Keep this task");
  await openPicker();
  expect(picker()?.parentElement).toBe(document.body);
  expect(document.activeElement).toBe(search());
  expect(Array.from(picker()!.querySelectorAll(".skill-scope"), (item) => item.textContent)).toEqual([
    "Project", "User", "Plugin", "Built-in",
  ]);
  expect(optionNames()).toEqual(["/audit", "/beta", "/review", "/report", "/help"]);
  expect(picker()?.querySelector(".skill-builtin")?.textContent).toBe("Built-in");
  const field = search()!;
  field.value = "inspect";
  field.dispatchEvent(new InputEvent("input", { bubbles: true }));
  await nextTick();
  expect(optionNames()).toEqual(["/review"]);
  expect(options()[0].textContent).toContain("Find issues in a diff.");
  await pick("review");
  await pick("review");
  expect(options()[0].getAttribute("aria-selected")).toBe("true");
  expect(options()[0].textContent).toContain("✓");
  expect(chipNames()).toEqual(["/review"]);

  let finish!: (result: TaskSkillsResult) => void;
  api.skills.mockReturnValueOnce(new Promise<TaskSkillsResult>((resolve) => { finish = resolve; }));
  picker()!.querySelector<HTMLButtonElement>(".skill-refresh")!.click();
  await nextTick();
  expect(api.skills).toHaveBeenLastCalledWith("/project", "codex", true);
  expect(picker()?.textContent).toContain("Loading skills");
  expect(wrapper.get(".nt-skill-chip").classes()).toContain("checking");
  finish({ ...skills, truncated: true });
  await flushPromises();
  expect(picker()?.textContent).toContain("first part of the skill catalog");
  expect(wrapper.get(".nt-skill-chip").classes()).toContain("available");
  await key("Escape", field);
  expect(document.activeElement).toBe(wrapper.get(".nt-add-skill").element);
  expect(taskInput().value).toBe("Keep this task");
});

it("keeps an inline picker inside the viewport and closes it on an outside pointer event", async () => {
  await form();
  vi.spyOn(taskInput(), "getBoundingClientRect").mockReturnValue({
    top: window.innerHeight - 100,
    bottom: window.innerHeight - 40,
    left: window.innerWidth - 100,
  } as DOMRect);
  await input("/audit");
  expect(picker()?.style.bottom).toBe("106px");
  expect(picker()?.style.left).toBe(`${window.innerWidth - 348}px`);
  launch().element.dispatchEvent(new Event("pointerdown", { bubbles: true }));
  await nextTick();
  expect(picker()).toBeNull();
  expect(taskInput().value).toBe("/audit");
});

it("preserves chips on project and Agent switches, blocks authoritative misses and resets for a new draft", async () => {
  await form({ initialProject: "/project" });
  await input("/review");
  await key("Enter");
  await flushPromises();
  expect(launch().element.disabled).toBe(false);

  api.skills.mockRejectedValueOnce(new Error("Discovery failed"));
  await wrapper.get('[data-testid="nt-change-project"]').trigger("click");
  await wrapper.get('[data-project-path="/other"]').trigger("click");
  await flushPromises();
  expect(chipNames()).toEqual(["/review"]);
  expect(wrapper.get(".nt-skill-chip").classes()).toContain("checking");
  expect(launch().element.disabled).toBe(false);
  await openPicker();
  expect(picker()?.textContent).toContain("Couldn’t load skills");

  api.skills.mockResolvedValueOnce({ ...skills, skills: [] });
  await wrapper.findAll(".nt-agent")[1].trigger("click");
  await flushPromises();
  expect(api.skills).toHaveBeenLastCalledWith("/other", "claude", undefined);
  expect(wrapper.get(".nt-skill-chip").classes()).toContain("unavailable");
  expect(wrapper.text()).toContain("Remove unavailable skills before starting the task.");
  await input("Keep the body");
  expect(launch().element.disabled).toBe(true);
  await wrapper.get(".nt-skill-chip").trigger("click");
  expect(launch().element.disabled).toBe(false);

  await wrapper.findAll(".nt-agent")[0].trigger("click");
  await flushPromises();
  await input("/review");
  await key("Enter");
  await flushPromises();
  await input("/report");
  expect(picker()).not.toBeNull();
  await wrapper.vm.applyPreselect("/project", null);
  expect(chipNames()).toEqual([]);
  expect(taskInput().value).toBe("");
  expect(picker()).toBeNull();
});

it.each([
  ["firstNativeRestGuided", "Codex expands the first skill", 2],
  ["guidedAll", "brief instructions to read the selected skills", 1],
] as const)("shows the %s hint at its selection threshold", async (deliveryMode, hint, threshold) => {
  api.skills.mockResolvedValue({ ...skills, deliveryMode });
  await form();
  await openPicker();
  expect(wrapper.text()).not.toContain(hint);
  await pick("review");
  if (threshold === 2) {
    expect(wrapper.text()).not.toContain(hint);
    await pick("audit");
  }
  expect(wrapper.text()).toContain(hint);
});

it("launches a skill-only task and surfaces the localized backend refusal", async () => {
  api.launch.mockRejectedValueOnce(new Error("skillUnavailable"));
  await form();
  await input("/review");
  await key("Enter");
  await flushPromises();
  await submit();
  expect(api.launch.mock.calls[0][0]).toMatchObject({ task: "", skills: ["review"] });
  expect(wrapper.get(".ntc-composer-dock .nt-error").text()).toContain("A selected skill is no longer available");
});

it("uses the Unicode body budget independently of the skill list", async () => {
  await form();
  await openPicker();
  await pick("review");
  await key("Escape", search()!);
  const body = "🧪".repeat(3000);
  await input(body);
  expect(launch().element.disabled).toBe(false);
  await input(`${body}a`);
  expect(launch().element.disabled).toBe(true);
  expect(wrapper.get(".nt-error").text()).toContain("3001");
});

it("keeps the empty-skill receipt byte-for-byte and keys skill retries by ordered names", async () => {
  api.launch.mockRejectedValue(new Error("Unknown outcome"));
  await form();
  await input("Task");
  await submit();
  const base = '["/project","Task","agent-default",null,null,null,null,null,null,false]';
  expect(JSON.parse(localStorage.getItem(receiptKey)!).key).toBe(base);
  expect(api.launch.mock.calls[0][0]).not.toHaveProperty("skills");
  await submit();
  expect(api.launch.mock.calls[1][0].operationId).toBe(api.launch.mock.calls[0][0].operationId);

  await openPicker();
  await pick("review");
  await pick("audit");
  await submit();
  const first = api.launch.mock.calls[2][0];
  expect(first.skills).toEqual(["review", "audit"]);
  expect(JSON.parse(localStorage.getItem(receiptKey)!).key).toBe(base.slice(0, -1) + ',["review","audit"]]');
  expect(first.operationId).not.toBe(api.launch.mock.calls[0][0].operationId);
  await submit();
  expect(api.launch.mock.calls[3][0].operationId).toBe(first.operationId);

  await wrapper.findAll(".nt-skill-chip")[0].trigger("click");
  await pick("review");
  await submit();
  expect(api.launch.mock.calls[4][0].skills).toEqual(["audit", "review"]);
  expect(api.launch.mock.calls[4][0].operationId).not.toBe(first.operationId);
});

it("keeps the newest todo list and project key when a slower draft resolves", async () => {
  let finishOld!: (entries: TodoEntry[]) => void;
  api.todos.mockReturnValueOnce(new Promise<TodoEntry[]>((resolve) => { finishOld = resolve; }));
  const newer = { id: "new", text: "Current todo", createdAtMs: 2 };
  api.todos.mockResolvedValueOnce([newer]);
  const mounting = form({ initialProject: "/project", initialTodo: "old" });
  await flushPromises();
  await wrapper.vm.applyPreselect("/other", "new");
  finishOld([{ id: "old", text: "Stale todo", createdAtMs: 1 }]);
  await mounting;
  await flushPromises();
  expect(api.todos).toHaveBeenLastCalledWith("/other-key");
  expect(wrapper.text()).toContain("Current todo");
  expect(wrapper.text()).not.toContain("Stale todo");
  await submit();
  expect(api.launch.mock.calls[0][0]).toMatchObject({
    workspace: "/other",
    task: "Please work on [Current todo](askhuman://todo/new).",
    todoProject: null, todoId: null, todoAttachments: [],
  });
});
