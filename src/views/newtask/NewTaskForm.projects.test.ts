import { flushPromises, mount, type VueWrapper } from "@vue/test-utils";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { i18n } from "../../i18n";
import type { NewTaskProject } from "../../lib/types";
import NewTaskForm from "./NewTaskForm.vue";

const api = vi.hoisted(() => ({
  cache: vi.fn(), scan: vi.fn(), pin: vi.fn(), add: vi.fn(), launch: vi.fn(),
  skills: vi.fn(), todos: vi.fn(), options: vi.fn(), remoteSkills: vi.fn(), remoteTodos: vi.fn(),
}));
vi.mock("@tauri-apps/api/event", () => ({ listen: async () => vi.fn() }));
vi.mock("@tauri-apps/plugin-dialog", () => ({ open: async () => ["/work/spec.md"] }));
vi.mock("../../lib/ipc", () => ({
  newTaskProjects: api.cache,
  newTaskProjectsRefreshed: api.scan,
  agentTaskWorkspacePin: api.pin,
  agentTaskWorkspaceAdd: api.add,
  newTaskLaunch: api.launch,
  newTaskSkills: api.skills,
  projectKeyOf: async (path: string) => path,
  todosList: api.todos,
  newTaskInit: async () => ({ popupSubmitKey: "cmdEnter", permissionPrompt: "agent-default" }),
  newTaskOptions: async () => ({ listed: true, models: agent.models, default: { efforts: [] } }),
  agentTaskReadiness: async () => [{ ...agent, binaryReady: true, lifecycleReady: true,
    integrationReady: true, integrationMode: "mcp", launchSupported: true }],
  codexLaunchStatus: async () => null,
  cursorLaunchStatus: async () => null,
  antigravityLaunchStatus: async () => null,
  dshLaunchStatus: async () => null,
  openPath: vi.fn(), openSettings: vi.fn(),
}));

type Request = {
  op: string;
  targetHost: string;
  opId: string;
  generation: number;
  operation: { kind: string; body: { workspaceId: string } };
};
vi.mock("../../lib/desktopV7", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../lib/desktopV7")>()),
  connectDesktopV7: async () => {
    let emit: (event: unknown) => void;
    return {
      onEvent(handler: typeof emit) { emit = handler; return vi.fn(); },
      close: vi.fn(),
      async send({ op, targetHost, opId, generation, operation }: Request) {
        if (op !== "targetTask") return;
        const body = operation.kind === "options"
          ? await api.options(targetHost)
          : operation.kind === "skills"
            ? await api.remoteSkills(targetHost, operation.body.workspaceId)
            : await api.remoteTodos(targetHost, operation.body.workspaceId);
        emit({ event: "targetTaskResult", opId, generation, body });
      },
    };
  },
}));

function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (error: Error) => void;
  const promise = new Promise<T>((yes, no) => { resolve = yes; reject = no; });
  return { promise, resolve, reject };
}

const hosts = ["local", "a", "b"].map((hostId) => ({
  hostId, hostName: "Mac " + hostId, online: true, brokerConnected: true, receivePaused: false,
  caps: { newTask: true }, recentProjects: [], agents: [],
}));
const agent = { kind: "claude", label: "Claude", ready: true, models: [{ id: "fast", label: "Fast", efforts: [] }] };
const skillList = { skills: [{ name: "review", scope: "user" }], deliveryMode: "nativeMulti", truncated: false };
const todo = { id: "t1", text: "Inspect changes", createdAtMs: 1 };
const local = (path: string, pinned = false): NewTaskProject => ({
  path, label: path.split("/").pop()!, pinned, source: "workspace",
});
const first = local("/work/first");
const second = local("/work/second");
function catalog(host: string, path = "/remote/" + host) {
  return {
    enabled: true, permissionMode: "agentDefault", agents: [agent],
    workspaces: [{ id: "id-" + host, label: "Repo " + host, path }],
  };
}

let w: VueWrapper<InstanceType<typeof NewTaskForm>>;
beforeEach(() => {
  localStorage.clear();
  i18n.global.locale.value = "en";
  vi.resetAllMocks();
  api.cache.mockResolvedValue([first, second]);
  api.scan.mockResolvedValue([first, second]);
  api.skills.mockResolvedValue(skillList);
  api.todos.mockResolvedValue([todo]);
  api.options.mockImplementation(catalog);
  api.remoteSkills.mockResolvedValue({ status: "ok", ...skillList });
  api.remoteTodos.mockResolvedValue({ todos: [] });
});
afterEach(() => {
  w?.unmount();
  vi.restoreAllMocks();
});

async function form(props: Partial<InstanceType<typeof NewTaskForm>["$props"]> = {}) {
  w = mount(NewTaskForm, { attachTo: document.body, props: { hosts, ...props }, global: { plugins: [i18n] } });
  await flushPromises();
}
const testId = (id: string) => `[data-testid="nt-${id}"]`;
const palette = testId("project-palette");
const change = testId("change-project");
const path = () => w.get(testId("project-path")).text();
const draft = () => w.get<HTMLTextAreaElement>("textarea").element.value;
const rows = () => w.findAll("[data-project-path]").map(row => row.attributes("data-project-path")).sort();
const pin = (project: NewTaskProject) => `[data-pin-path="${project.path}"]`;
async function click(selector: string) {
  await w.get(selector).trigger("click");
  await flushPromises();
}
const browse = (host: string) => click(`[data-host-id="${host}"]`);
const pick = (project: string) => click(`[data-project-path="${project}"]`);
const cancel = () => click(testId("palette-cancel"));

it.each([true, false])("preserves a synthetic selection across a scan (indexed after scan: %s)", async indexed => {
  const extra = local("/Users/me/unindexed-repo");
  const scan = deferred<NewTaskProject[]>();
  api.cache.mockResolvedValue([first]);
  api.scan.mockReturnValue(scan.promise);
  await form({ initialProject: extra.path });
  expect(path()).toBe(extra.path);
  await click(change);
  expect(rows()).toEqual([extra.path, first.path]);
  scan.resolve(indexed ? [second, { ...extra, label: "Indexed" }] : [second]);
  await flushPromises();
  expect(rows()).toEqual([extra.path, second.path]);
  await cancel();
  expect(path()).toBe(extra.path);
  expect(w.get(testId("project-name")).text()).toBe(indexed ? "Indexed" : extra.label);
});

it("uses the first cached project immediately and keeps the cache on scan failure", async () => {
  const scan = deferred<NewTaskProject[]>();
  api.scan.mockReturnValue(scan.promise);
  vi.spyOn(console, "warn").mockImplementation(() => {});
  await form();
  expect(api.scan).toHaveBeenCalledOnce();
  expect(path()).toBe(first.path);
  await click(change);
  scan.reject(new Error("scan unavailable"));
  await flushPromises();
  expect(rows()).toEqual([first.path, second.path]);
});

it("waits for the cold scan before auto-selecting", async () => {
  const scan = deferred<NewTaskProject[]>();
  api.cache.mockResolvedValue([]);
  api.scan.mockReturnValue(scan.promise);
  await form();
  expect(w.find(".nt-spinner").exists()).toBe(true);
  expect(w.find("textarea").exists()).toBe(false);
  scan.resolve([second, first]);
  await flushPromises();
  expect(path()).toBe(second.path);
});

it("hides project switching for a local lock", async () => {
  await form({ lockProject: first.path });
  expect(path()).toBe(first.path);
  expect(w.find(change).exists()).toBe(false);
});

it("disables project switching while launch is pending", async () => {
  const launch = deferred<void>();
  api.launch.mockReturnValue(launch.promise);
  await form();
  await w.get("textarea").setValue("Task");
  await click(".nt-btn-launch");
  expect(api.launch).toHaveBeenCalledOnce();
  expect(w.get(change).attributes("disabled")).toBeDefined();
  await click(change);
  expect(w.find(palette).exists()).toBe(false);
  launch.resolve();
  await flushPromises();
});

it.each([
  [testId("model-pill"), testId("task-settings")],
  [testId("perm-pill"), testId("perm-pop")],
  [testId("mark-pill"), testId("mark")],
  [".nt-add-skill", ".skill-picker"],
])("dismisses the open %s popover when changing project", async (button, popover) => {
  await form();
  await click(button);
  expect(document.querySelector(popover)).toBeTruthy();
  await click(change);
  expect(w.find(palette).exists()).toBe(true);
  expect(document.querySelector(popover)).toBeNull();
  await cancel();
  expect(document.querySelector(popover)).toBeNull();
});

describe.each(["success", "failure"])("late Mac A %s", outcome => {
  it.each(["pending", "ready", "blocked"])("leaves Mac B's %s state intact", async state => {
    const a = deferred<ReturnType<typeof catalog>>();
    const b = deferred<ReturnType<typeof catalog>>();
    api.options.mockReturnValueOnce(a.promise).mockReturnValueOnce(b.promise);
    await form();
    await click(change);
    await browse("a");
    await browse("b");
    expect(api.options.mock.calls).toEqual([["a"], ["b"]]);
    if (state === "ready") b.resolve(catalog("b"));
    if (state === "blocked") b.reject(new Error("B failed"));
    await flushPromises();
    if (outcome === "failure") a.reject(new Error("A failed"));
    else a.resolve(catalog("a"));
    await flushPromises();
    if (state === "blocked") {
      expect(w.get(".nt-error").text()).toContain("B failed");
      expect(rows()).toEqual([]);
      return;
    }
    if (state === "pending") {
      expect(w.get(palette).find(".nt-spinner").exists()).toBe(true);
      expect(rows()).toEqual([]);
      b.resolve(catalog("b"));
      await flushPromises();
    }
    expect(rows()).toEqual(["id-b"]);
    expect(w.find(".nt-error").exists()).toBe(false);
  });
});

it("shows an offline block when the browsed Mac disconnects", async () => {
  await form();
  await click(change);
  await browse("a");
  await w.setProps({ hosts: hosts.map(h => ({ ...h, online: h.hostId !== "a" })) });
  expect(w.get(".nt-error").text()).toBe("Mac a is offline");
  expect(rows()).toEqual([]);
});

it.each(["blocked", "transport"])("shows a %s error and resets browsing on reopen", async kind => {
  if (kind === "blocked") api.options.mockResolvedValueOnce({ enabled: false, blocked: "unknownReason" });
  else api.options.mockRejectedValueOnce(new Error("lost"));
  await form();
  await click(change);
  await browse("a");
  expect(w.get(".nt-error").text()).toBe(kind === "blocked"
    ? "Unable to start tasks on Mac a (unknownReason)." : "Could not load options from Mac a: Error: lost");
  await cancel();
  await click(change);
  expect(w.get('[data-host-id="local"]').attributes("aria-selected")).toBe("true");
  expect(rows()).toEqual([first.path, second.path]);
  expect(w.find(".nt-error").exists()).toBe(false);
});

it("pins an indexed workspace directly and ignores duplicate clicks until settled", async () => {
  const pending = deferred<void>();
  api.pin.mockReturnValue(pending.promise);
  await form();
  await click(change);
  const button = w.get<HTMLButtonElement>(pin(first)).element;
  // Dispatch both before Vue patches the disabled attribute.
  button.click();
  button.click();
  await flushPromises();
  expect(button.disabled).toBe(true);
  expect(api.pin.mock.calls).toEqual([[first.path, true]]);
  expect(api.add).not.toHaveBeenCalled();
  api.cache.mockResolvedValue([local(first.path, true)]);
  pending.resolve();
  await flushPromises();
  expect(w.get(pin(first)).attributes("aria-pressed")).toBe("true");
});

it("adds a missing indexed workspace and launches from its canonical path", async () => {
  const canonical = local("/real/first", true);
  api.pin.mockRejectedValueOnce(new Error("workspace not found"));
  api.add.mockResolvedValue(canonical);
  await form();
  api.cache.mockResolvedValue([canonical, second]);
  await click(change);
  await click(pin(first));
  expect(api.add.mock.calls).toEqual([[first.path]]);
  expect(api.pin.mock.calls).toEqual([[first.path, true], [canonical.path, true]]);
  expect(rows()).toEqual([canonical.path, second.path]);
  await cancel();
  expect(path()).toBe(canonical.path);
  await w.get("textarea").setValue("Task");
  await click(".nt-btn-launch");
  expect(api.launch).toHaveBeenCalledWith(expect.objectContaining({ workspace: canonical.path }));
});

it("re-enables pin after an unrelated failure without adding the workspace", async () => {
  vi.spyOn(console, "warn").mockImplementation(() => {});
  api.pin.mockRejectedValueOnce(new Error("disk full"));
  await form();
  await click(change);
  await click(pin(first));
  expect(api.pin.mock.calls).toEqual([[first.path, true]]);
  expect(api.add).not.toHaveBeenCalled();
  expect(w.get(pin(first)).attributes("disabled")).toBeUndefined();
  expect(w.get(pin(first)).attributes("aria-pressed")).toBe("false");
});

it("keeps both pins when the first mutation reload finishes last", async () => {
  const older = deferred<NewTaskProject[]>();
  const newer = deferred<NewTaskProject[]>();
  await form();
  api.cache.mockReturnValueOnce(older.promise).mockReturnValueOnce(newer.promise);
  await click(change);
  await click(pin(first));
  await click(pin(second));
  expect(api.pin.mock.calls).toEqual([[first.path, true], [second.path, true]]);
  newer.resolve([local(first.path, true), local(second.path, true)]);
  await flushPromises();
  expect(w.get(pin(second)).attributes("aria-pressed")).toBe("true");
  older.resolve([local(first.path, true), second]);
  await flushPromises();
  for (const project of [first, second]) {
    expect(w.get(pin(project)).attributes("aria-pressed")).toBe("true");
    expect(w.get(pin(project)).attributes("disabled")).toBeUndefined();
  }
});

it("browses, refreshes and pins locally without replacing the remote catalog or draft", async () => {
  const scan = deferred<NewTaskProject[]>();
  api.cache.mockResolvedValue([first]);
  api.scan.mockReturnValue(scan.promise);
  await form({ initialHost: "a" });
  await w.get("textarea").setValue("Remote draft");
  await click(change);
  await browse("local");
  expect(rows()).toEqual([first.path]);
  scan.resolve([first, second]);
  await flushPromises();
  expect(rows()).toEqual([first.path, second.path]);
  api.cache.mockResolvedValue([first, local(second.path, true)]);
  await click(pin(second));
  expect(w.get(pin(second)).attributes("aria-pressed")).toBe("true");
  await browse("a");
  expect(rows()).toEqual(["id-a"]);
  await cancel();
  expect(path()).toBe("/remote/a");
  expect(draft()).toBe("Remote draft");
  expect(api.skills).not.toHaveBeenCalled();
  expect(api.remoteTodos.mock.calls).toEqual([["a", "id-a"]]);
});

it("keeps todo and error on reselection but resets them and reloads on project change", async () => {
  api.launch.mockRejectedValue(new Error("launch denied"));
  await form();
  await w.vm.applyPreselect(first.path, todo.id, "local");
  await flushPromises();
  await click(".nt-btn-launch");
  expect(w.get(".nt-error").text()).toContain("launch denied");
  api.todos.mockClear().mockResolvedValue([{ ...todo, id: "t2", text: "Other task" }]);
  await click(change);
  await pick(first.path);
  expect(api.todos).not.toHaveBeenCalled();
  expect(w.get(testId("ctx-todo")).text()).toContain(todo.text);
  expect(w.get(".nt-error").text()).toContain("launch denied");
  await click(change);
  await pick(second.path);
  expect(api.todos.mock.calls).toEqual([[second.path]]);
  expect(w.get(".ntc-todo-item").text()).toContain("Other task");
  expect(w.find(testId("ctx-todo")).exists()).toBe(false);
  expect(w.find(".nt-error").exists()).toBe(false);
});

async function selectSkill() {
  await click(".nt-add-skill");
  document.querySelector<HTMLButtonElement>(".skill-option")!.click();
  await flushPromises();
  expect(w.get(".nt-skill-chip").text()).toContain("review");
}

it("commits local to A to B using browsed options and only requests skills for each host's own workspace", async () => {
  api.remoteTodos.mockResolvedValue({ todos: [todo] });
  await form();
  await w.get("textarea").setValue("Keep me");
  for (const host of ["a", "b"]) {
    await click(".ntc-todo-item");
    expect(w.get(testId("ctx-todo")).text()).toContain(todo.text);
    await selectSkill();
    await click(change);
    await browse(host);
    await pick("id-" + host);
    expect(path()).toBe("/remote/" + host);
    expect(draft()).toBe("Keep me");
    expect(w.find(".nt-skill-chip").exists()).toBe(false);
    expect(w.find(testId("ctx-todo")).exists()).toBe(false);
  }
  expect(api.options.mock.calls).toEqual([["a"], ["b"]]);
  expect(api.skills.mock.calls.map(([workspace]) => workspace)).toEqual([first.path]);
  expect(api.remoteSkills.mock.calls).toEqual([["a", "id-a"], ["b", "id-b"]]);
  expect(api.remoteTodos.mock.calls).toEqual([["a", "id-a"], ["b", "id-b"]]);
});

it.each(["", "   ", "Draft"])("cancels the initial neutral pick only with blank text (%j)", async text => {
  await form({ requireProjectPick: true });
  expect(rows()).toEqual([first.path, second.path]);
  expect(api.todos).not.toHaveBeenCalled();
  expect(api.skills).not.toHaveBeenCalled();
  if (text) await w.get("textarea").setValue(text);
  if (text) await cancel();
  else await w.get(testId("project-search")).trigger("keydown", { key: "Escape" });
  expect(w.find(palette).exists()).toBe(false);
  if (text.trim()) {
    expect(w.emitted("cancel")).toBeUndefined();
    expect(draft()).toBe(text);
  } else {
    expect(w.emitted("cancel")).toHaveLength(1);
  }
});

it("keeps an explicitly picked project on later cancel with an empty draft", async () => {
  await form({ requireProjectPick: true });
  await pick(second.path);
  await click(change);
  await cancel();
  expect(w.emitted("cancel")).toBeUndefined();
  expect(path()).toBe(second.path);
});

it("preserves text, todo, skill and attachment on Escape after browsing another Mac", async () => {
  await form();
  await click(".ntc-todo-item");
  await selectSkill();
  await click(testId("attach-btn"));
  await w.get("textarea").setValue("Draft");
  await click(change);
  await browse("a");
  await w.get(testId("project-search")).trigger("keydown", { key: "Escape" });
  await flushPromises();
  expect(w.emitted("cancel")).toBeUndefined();
  expect(w.find(palette).exists()).toBe(false);
  expect(path()).toBe(first.path);
  expect(draft()).toBe("Draft");
  expect(w.get(testId("ctx-todo")).text()).toContain(todo.text);
  expect(w.get(".nt-skill-chip").text()).toContain("review");
  expect(w.get(".reply-file .rf-name").text()).toBe("spec.md");
  expect(api.remoteSkills).not.toHaveBeenCalled();
  expect(api.remoteTodos).not.toHaveBeenCalled();
});

const drive = String.raw`C:\work\app`;
it.each([
  ["initialProject", "id-a", "/remote/a"],
  ["initialProject", "/remote/a", "/remote/a"],
  ["initialProject", drive, String.raw`\\?\C:\work\app`],
  ["lockProject", "id-a", "/remote/a"],
  ["lockProject", "/remote/a", "/remote/a"],
  ["lockProject", String.raw`\\?\C:\work\app`, drive],
])("resolves remote %s %s to the workspace ID", async (prop, candidate, remotePath) => {
  const options = catalog("a", remotePath);
  options.workspaces.unshift(...catalog("other").workspaces);
  api.options.mockResolvedValue(options);
  await form({ initialHost: "a", [prop]: candidate });
  expect(w.find(palette).exists()).toBe(false);
  expect(api.remoteTodos.mock.calls).toEqual([["a", "id-a"]]);
  expect(api.remoteSkills.mock.calls).toEqual([["a", "id-a"]]);
});

it("requires a pick when Windows drive case and slash direction differ", async () => {
  api.options.mockResolvedValue(catalog("a", drive));
  await form({ initialHost: "a", initialProject: "c:/work/app" });
  expect(rows()).toEqual(["id-a"]);
  expect(api.remoteTodos).not.toHaveBeenCalled();
});

it("requires reselection when a remote lock returns but its manual replacement disappears", async () => {
  await form({ initialHost: "a", lockProject: "/remote/original" });
  expect(rows()).toEqual(["id-a"]);
  expect(w.find(testId("target-host")).exists()).toBe(false);
  expect(api.remoteTodos).not.toHaveBeenCalled();
  await pick("id-a");
  expect(w.emitted("targetMeta")).toEqual([[{ label: "Repo a", path: "/remote/a" }]]);
  expect(path()).toBe("/remote/a");
  api.options.mockResolvedValue(catalog("original"));
  await click(testId("model-pill"));
  await click(".nt-refresh-options");
  expect(rows()).toEqual(["id-original"]);
  expect(w.find(testId("target-host")).exists()).toBe(false);
  expect(w.emitted("targetMeta")).toHaveLength(1);
  expect(api.remoteSkills.mock.calls).toEqual([["a", "id-a"]]);
  expect(api.remoteTodos.mock.calls).toEqual([["a", "id-a"]]);
  await pick("id-original");
  expect(w.emitted("targetMeta")?.[1]).toEqual([{ label: "Repo original", path: "/remote/original" }]);
  expect(api.remoteTodos).toHaveBeenLastCalledWith("a", "id-original");
});
