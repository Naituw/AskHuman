import { flushPromises, mount, type VueWrapper } from "@vue/test-utils";
import { nextTick } from "vue";
import { afterAll, afterEach, beforeAll, beforeEach, expect, it, vi } from "vitest";
import { i18n } from "../../i18n";
import type { TaskSkillsResult } from "../../lib/types";
import NewTaskForm from "./NewTaskForm.vue";

const api = vi.hoisted(() => ({
  skills: vi.fn(),
  launch: vi.fn(),
  pin: vi.fn(),
  projects: async () => [{ path: "/work/app", label: "App", source: "todos", pinned: false }],
}));

const agents = ["Codex", "Claude"].map(label => ({
  kind: label.toLowerCase(), label, ready: true, launchSupported: true,
  binaryReady: true, integrationReady: true, lifecycleReady: true, integrationMode: "mcp",
}));

vi.mock("@tauri-apps/api/event", () => ({ listen: async () => vi.fn() }));
vi.mock("../../lib/ipc", () => ({
  agentTaskReadiness: async () => agents,
  agentTaskWorkspaceAdd: async () => ({ path: "/work/canonical" }),
  agentTaskWorkspacePin: api.pin,
  codexLaunchStatus: async () => ({ preference: "terminal", target: "terminal", integrated: true }),
  cursorLaunchStatus: async () => null,
  antigravityLaunchStatus: async () => null,
  dshLaunchStatus: async () => null,
  newTaskInit: async () => ({ popupSubmitKey: "enter", permissionPrompt: "agent-default" }),
  newTaskOptions: async () => ({
    listed: true, models: [{ id: "default", label: "Model", efforts: [] }],
    default: { efforts: [] }, speedControl: false, maxControl: false,
  }),
  newTaskLaunch: api.launch,
  newTaskSkills: api.skills,
  newTaskProjects: api.projects,
  newTaskProjectsRefreshed: api.projects,
  openPath: vi.fn(),
  openSettings: vi.fn(),
  projectKeyOf: async (path: string) => path,
  todosList: async () => [],
  sessionMarksLoad: async () => ({}),
}));

type Request = {
  op: string;
  targetHost: string;
  opId: string;
  generation: number;
  operation: { kind: string; body: Record<string, unknown> };
};
const requests: { host: string; body: Request["operation"]["body"]; reply: (body: unknown) => void }[] = [];

vi.mock("../../lib/desktopV7", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../lib/desktopV7")>()),
  connectDesktopV7: async () => {
    const handlers = new Set<(event: unknown) => void>();
    return {
      onEvent(handler: (event: unknown) => void) {
        handlers.add(handler);
        return () => handlers.delete(handler);
      },
      close: () => handlers.clear(),
      async send({ op, targetHost, opId, generation, operation }: Request) {
        if (op !== "targetTask") return;
        const reply = (body: unknown) => {
          for (const handler of handlers) handler({ event: "targetTaskResult", opId, generation, body });
        };
        if (operation.kind === "skills") {
          requests.push({ host: targetHost, body: operation.body, reply });
        } else if (operation.kind === "options") {
          reply({
            enabled: true, permissionMode: "agentDefault", agents,
            workspaces: [{ id: "w1", label: "App", path: "/work/app" }],
          });
        } else if (operation.kind === "todos") {
          reply({ workspaceId: "w1", todos: [], overflow: 0 });
        }
      },
    };
  },
}));

const eight = ["review", "audit", "refactor", "build", "check", "format", "lint", "test"];
function catalog(...names: string[]): TaskSkillsResult {
  return { skills: names.map(name => ({ name, scope: "project" })), deliveryMode: "nativeMulti", truncated: false };
}

let wrapper: VueWrapper<InstanceType<typeof NewTaskForm>>;
beforeAll(() => {
  Object.defineProperty(HTMLElement.prototype, "scrollIntoView", { configurable: true, value: vi.fn() });
});
afterAll(() => { Reflect.deleteProperty(HTMLElement.prototype, "scrollIntoView"); });
beforeEach(() => {
  localStorage.clear();
  i18n.global.locale.value = "en";
  requests.length = 0;
  api.launch.mockReset();
  api.skills.mockReset().mockResolvedValue(catalog(...eight, "ninth"));
});
afterEach(() => wrapper.unmount());

async function form(initialHost?: string) {
  wrapper = mount(NewTaskForm, {
    attachTo: document.body, global: { plugins: [i18n] },
    props: { initialProject: "/work/app", initialHost },
  });
  await flushPromises();
}

const textarea = () => wrapper.get("textarea");
const picker = () => document.querySelector(".skill-picker");
const browse = () => wrapper.get(".nt-add-skill").trigger("click");
const options = () => Array.from(document.querySelectorAll(".skill-picker .skill-name"), el => el.textContent);
const chips = () => wrapper.findAll(".nt-skill-chip > span:first-child").map(el => el.text());

async function input(text: string, caret = text.length, isComposing = false) {
  const el = textarea().element;
  el.value = text;
  el.setSelectionRange(caret, caret);
  el.dispatchEvent(new InputEvent("input", { bubbles: true, isComposing }));
  await nextTick();
}

async function key(key: string, init: KeyboardEventInit = {}, type = "keydown") {
  const event = new KeyboardEvent(type, { key, bubbles: true, cancelable: true, ...init });
  textarea().element.dispatchEvent(event);
  await nextTick();
  return event;
}

async function pick(name: string) {
  const option = Array.from(document.querySelectorAll<HTMLButtonElement>(".skill-option"))
    .find(el => el.querySelector(".skill-name")?.textContent === "/" + name);
  option!.click();
  await nextTick();
}

it.each([{ status: "failed", reason: "unavailable" }, { status: "failed" }])(
  "recovers from remote skills error %j with a fresh forced request",
  async failure => {
    await form("mac-a");
    const initial = { workspaceId: "w1", agentKind: "codex", reqId: expect.any(String) };
    expect(requests).toHaveLength(1);
    expect(requests[0].body).toStrictEqual(initial);
    requests[0].reply(failure);
    await flushPromises();
    await browse();
    expect(picker()?.textContent).toContain("Couldn’t load skills");

    picker()!.querySelector<HTMLButtonElement>(".skill-refresh")!.click();
    await nextTick();
    expect(requests).toHaveLength(2);
    expect(requests[1].body).toStrictEqual({ ...initial, forceReload: true });
    expect(requests[1].body.reqId).not.toBe(requests[0].body.reqId);
    requests[1].reply({ status: "ok", ...catalog("remote"), truncated: true });
    await flushPromises();
    expect(options()).toEqual(["/remote"]);
    expect(picker()?.textContent).not.toContain("Couldn’t load skills");
    expect(picker()?.textContent).toContain("first part of the skill catalog");
    expect(api.skills).not.toHaveBeenCalled();
  },
);

it("ignores a late catalog from the previous host for the same workspace ID", async () => {
  await form("mac-a");
  await wrapper.vm.applyPreselect("/work/app", null, "mac-b");
  await flushPromises();
  expect(requests.map(req => req.host)).toEqual(["mac-a", "mac-b"]);
  requests[1].reply({ status: "ok", ...catalog("current") });
  await flushPromises();
  await browse();
  expect(options()).toEqual(["/current"]);
  requests[0].reply({ status: "ok", ...catalog("old") });
  await flushPromises();
  expect(options()).toEqual(["/current"]);
});

it("toggles browse, suppresses inline filtering while browsing and dismisses an active token", async () => {
  await form();
  await browse();
  await input("/rev");
  expect(picker()?.querySelector("input")).toBeTruthy();
  expect(options()).toContain("/audit");
  await browse();
  expect(picker()).toBeNull();
  await textarea().trigger("click");
  expect(options()).toEqual(["/review"]);
  await browse();
  expect(picker()?.querySelector("input")).toBeTruthy();
  await browse();
  await textarea().trigger("select");
  expect(picker()).toBeNull();
});

it.each(["model", "perm", "mark"])("coordinates the %s menu with browse and slash", async menu => {
  await form();
  const pill = wrapper.get(`[data-testid="nt-${menu}-pill"]`);
  await pill.trigger("click");
  expect(pill.attributes("aria-expanded")).toBe("true");
  await browse();
  expect(pill.attributes("aria-expanded")).toBe("false");
  expect(picker()).toBeTruthy();
  await pill.trigger("click");
  expect(picker()).toBeNull();
  expect(pill.attributes("aria-expanded")).toBe("true");
  await input("/rev");
  expect(options()).toEqual(["/review"]);
  expect(pill.attributes("aria-expanded")).toBe("false");
  await pill.trigger("click");
  expect(picker()).toBeNull();
});

it.each([["/ref", "/refactor"], ["do /rev", "/review"]])(
  "keeps the dismissed token closed until the query or range changes to %s",
  async (changed, expected) => {
    await form();
    await input("/rev");
    expect(options()).toEqual(["/review"]);
    await key("Escape");
    expect(picker()).toBeNull();
    for (const event of ["click", "select", "input"]) {
      await textarea().trigger(event);
      expect(picker()).toBeNull();
    }
    await input(changed);
    expect(options()).toEqual([expected]);
  },
);

it("forgets a dismissed query on preselection even at identical offsets", async () => {
  await form();
  await input("/rev");
  expect((await key("Escape")).defaultPrevented).toBe(true);
  expect(picker()).toBeNull();
  await wrapper.vm.applyPreselect("/work/app", null);
  await input("/rev");
  expect(options()).toEqual(["/review"]);
});

it("suspends inline results during composition and syncs on compositionend", async () => {
  await form();
  await input("/rev", 4, true);
  expect(picker()).toBeNull();
  await input("/rev");
  expect(options()).toEqual(["/review"]);
  await textarea().trigger("compositionstart");
  expect(picker()).toBeNull();
  await input("/ref");
  expect(picker()).toBeNull();
  await textarea().trigger("compositionend");
  expect(options()).toEqual(["/refactor"]);
});

it.each(["ArrowLeft", "ArrowRight", "Home", "End"])("syncs the caret on unguarded %s keyup", async navigation => {
  await form();
  await input("/rev task", 0);
  textarea().element.setSelectionRange(4, 4);
  await key(navigation, { keyCode: 229 }, "keyup");
  expect(picker()).toBeNull();
  await key(navigation, { isComposing: true }, "keyup");
  expect(picker()).toBeNull();
  await key("a", {}, "keyup");
  expect(picker()).toBeNull();
  await key(navigation, {}, "keyup");
  expect(options()).toEqual(["/review"]);
});

it("guards bare Enter during composition and legacy IME keydown on a launchable draft", async () => {
  await form();
  await input("Task");
  expect(wrapper.get<HTMLButtonElement>(".nt-btn-launch").element.disabled).toBe(false);
  await textarea().trigger("compositionstart");
  expect((await key("Enter")).defaultPrevented).toBe(false);
  await textarea().trigger("compositionend");
  expect((await key("Enter", { keyCode: 229 })).defaultPrevented).toBe(false);
  await flushPromises();
  expect(api.launch).not.toHaveBeenCalled();
  await key("Enter");
  await flushPromises();
  expect(api.launch).toHaveBeenCalledOnce();
});

it("leaves a ninth token intact but consumes a duplicate without reordering eight chips", async () => {
  await form();
  await browse();
  for (const name of eight) await pick(name);
  await browse();
  const expected = eight.map(name => "/" + name);
  expect(chips()).toEqual(expected);
  await input("do /ninth now", 9);
  expect(options()).toEqual(["/ninth"]);
  expect((await key("Enter")).defaultPrevented).toBe(true);
  expect(textarea().element.value).toBe("do /ninth now");
  expect(chips()).toEqual(expected);
  await input("do /audit now", 9);
  expect(options()).toEqual(["/audit"]);
  await key("Enter");
  await nextTick();
  expect(textarea().element.value).toBe("do  now");
  expect(textarea().element.selectionStart).toBe(3);
  expect(textarea().element.selectionEnd).toBe(3);
  expect(chips()).toEqual(expected);
  expect(picker()).toBeNull();
  expect(api.launch).not.toHaveBeenCalled();
});

const hint = () => wrapper.find(".ntc-alert.info .nt-note");

it("updates the two-skill guidance when switching agents and hides it after removal", async () => {
  api.skills.mockResolvedValue({ ...catalog(...eight), deliveryMode: "firstNativeRestGuided" });
  await form();
  await browse();
  await pick("review");
  expect(hint().exists()).toBe(false);
  await pick("audit");
  expect(hint().text()).toContain("Codex expands the first skill");
  expect(picker()).toBeTruthy();
  await wrapper.findAll(".nt-agent")[1].trigger("click");
  await flushPromises();
  expect(picker()).toBeNull();
  expect(chips()).toEqual(["/review", "/audit"]);
  expect(hint().text()).toContain("Claude expands the first skill");
  await wrapper.get(".nt-skill-chip").trigger("click");
  expect(chips()).toEqual(["/audit"]);
  expect(hint().exists()).toBe(false);
});

it("keeps nativeMulti silent with multiple chips", async () => {
  await form();
  await browse();
  await pick("review");
  await pick("audit");
  expect(chips()).toEqual(["/review", "/audit"]);
  expect(hint().exists()).toBe(false);
});

it("dismisses browse when a pending pin resolves the current project to its canonical path", async () => {
  let finish!: () => void;
  api.pin.mockReturnValueOnce(new Promise<void>(resolve => { finish = resolve; }));
  await form();
  await wrapper.get('[data-testid="nt-change-project"]').trigger("click");
  await wrapper.get('[data-pin-path="/work/app"]').trigger("click");
  expect(api.pin).toHaveBeenCalledWith("/work/canonical", true);
  await wrapper.get('[data-project-path="/work/app"]').trigger("click");
  await flushPromises();
  await browse();
  expect(picker()).toBeTruthy();
  finish();
  await flushPromises();
  expect(api.skills).toHaveBeenLastCalledWith("/work/canonical", "codex", undefined);
  expect(picker()).toBeNull();
});
