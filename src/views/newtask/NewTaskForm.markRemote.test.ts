// The mark of a task that starts on another Mac (docs/specs/session-marks.md D16, §9.2): the control is offered when that Mac says its Agent
// can carry one, the mark travels in the create request, and a request that asks for something else is another request.
import { flushPromises, mount, type VueWrapper } from "@vue/test-utils";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import NewTaskForm from "./NewTaskForm.vue";
import { i18n } from "../../i18n";
import { resetSessionMarksForTest, sessionMarks } from "../../lib/sessionMarkStore";

const mac = vi.hoisted(() => ({
  handlers: new Set<(event: unknown) => void>(),
  /** What the form asked the other Mac, in order. */
  asked: [] as { kind: string; body?: Record<string, unknown> }[],
  /** The Agents that Mac offers. */
  agents: [] as Record<string, unknown>[],
  /** How that Mac answers a create; "unanswered" is a Mac that never says anything back. */
  create: { stage: "launched", agentKey: "claude:s9" } as Record<string, unknown> | "unanswered",
}));

vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn(async () => vi.fn()) }));
vi.mock("../../lib/ipc", () => ({
  agentTaskReadiness: vi.fn(async () => []),
  agentTaskWorkspaceAdd: vi.fn(async () => ({})),
  agentTaskWorkspacePin: vi.fn(async () => undefined),
  codexLaunchStatus: vi.fn(async () => null),
  cursorLaunchStatus: vi.fn(async () => null),
  antigravityLaunchStatus: vi.fn(async () => null),
  dshLaunchStatus: vi.fn(async () => null),
  newTaskInit: vi.fn(async () => ({ popupSubmitKey: "cmdEnter", permissionPrompt: "agent-default" })),
  newTaskOptions: vi.fn(async () => ({ listed: false, models: [], default: { efforts: [] }, speedControl: false, maxControl: false })),
  newTaskLaunch: vi.fn(),
  newTaskSkills: vi.fn(async () => ({ skills: [], deliveryMode: "nativeMulti", truncated: false })),
  newTaskProjects: vi.fn(async () => []),
  newTaskProjectsRefreshed: vi.fn(async () => []),
  openPath: vi.fn(),
  openSettings: vi.fn(),
  projectKeyOf: vi.fn(async () => "/project"),
  todosList: vi.fn(async () => []),
  sessionMarksLoad: vi.fn(async () => ({})),
  sessionEditMark: vi.fn(),
}));
vi.mock("../../lib/desktopV7", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../lib/desktopV7")>()),
  connectDesktopV7: vi.fn(async () => ({
    send: vi.fn(async (message: { op: string; opId?: string; generation?: number; operation?: { kind: string; body?: Record<string, unknown> } }) => {
      if (message.op !== "targetTask" || !message.operation) return;
      const operation = message.operation;
      mac.asked.push(operation);
      const body =
        operation.kind === "options"
          ? {
              enabled: true,
              permissionMode: "agentDefault",
              workspaces: [{ id: "w1", label: "App", path: "/work/app" }],
              agents: mac.agents,
            }
          : operation.kind === "todos"
            ? { workspaceId: "w1", todos: [], overflow: 0 }
            : operation.kind === "skills"
              ? { status: "ok", skills: [], deliveryMode: "nativeMulti" }
              : operation.kind === "create"
                ? mac.create
                : {};
      queueMicrotask(() => {
        for (const handler of [...mac.handlers]) {
          if (body === "unanswered") handler({ event: "operationError", opId: message.opId, error: "timeout" });
          else handler({ event: "targetTaskResult", opId: message.opId, generation: message.generation, body });
        }
      });
    }),
    uploadFiles: vi.fn(async () => []),
    onEvent: (handler: (event: unknown) => void) => {
      mac.handlers.add(handler);
      return () => mac.handlers.delete(handler);
    },
    close: () => undefined,
  })),
}));

const agent = (kind: string, extra: Record<string, unknown> = {}) => ({ kind, label: kind, ready: true, ...extra });

let wrapper: VueWrapper | undefined;
beforeEach(() => {
  localStorage.clear();
  resetSessionMarksForTest();
  i18n.global.locale.value = "en";
  mac.handlers.clear();
  mac.asked.length = 0;
  mac.create = { stage: "launched", agentKey: "claude:s9" };
  mac.agents = [agent("claude", { markPreset: true }), agent("codex")];
});
afterEach(() => {
  wrapper?.unmount();
  wrapper = undefined;
  resetSessionMarksForTest();
});

async function form(kind: "claude" | "codex") {
  wrapper = mount(NewTaskForm, { props: { initialHost: "mac-2" }, global: { plugins: [i18n] } });
  await flushPromises();
  const row = wrapper.findAll(".nt-agent").find((el) => el.text().includes(kind))!;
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
const created = () => mac.asked.filter((operation) => operation.kind === "create");

it("sends the mark that was made with the task the other Mac is asked to start", async () => {
  await form("claude");
  expect(pill().exists()).toBe(true);
  await openMarkMenu();
  await typeInto("[data-testid=nt-mark] .smf-gly input", "f");
  await typeInto("[data-testid=nt-mark] .smf-lbl input", "前端");
  await wrapper!.get('[data-testid=nt-mark] .smf-color[aria-label="Blue"]').trigger("click");
  await start();
  expect(created()).toHaveLength(1);
  expect(created()[0].body).toMatchObject({ agentKind: "claude", mark: { glyph: "F", color: "blue", label: "前端" } });
});

it("asks for a task without a mark key when none was made", async () => {
  await form("claude");
  await start();
  expect(created()).toHaveLength(1);
  expect(created()[0].body).not.toHaveProperty("mark");
});

it("offers no mark for an Agent that the other Mac does not say can carry one", async () => {
  await form("codex");
  expect(pill().exists()).toBe(false);
  await start();
  expect(created()[0].body).toMatchObject({ agentKind: "codex" });
  expect(created()[0].body).not.toHaveProperty("mark");
});

it("offers no mark when the other Mac predates marks and says nothing of them", async () => {
  mac.agents = [agent("claude"), agent("codex")];
  await form("claude");
  expect(pill().exists()).toBe(false);
});

it("holds the launch back while the label cannot be a label", async () => {
  await form("claude");
  await openMarkMenu();
  await typeInto("[data-testid=nt-mark] .smf-lbl input", "far too long for a label");
  expect(wrapper!.get(".nt-btn-launch").attributes("disabled")).toBeDefined();
  await typeInto("[data-testid=nt-mark] .smf-lbl input", "iOS发版");
  expect(wrapper!.get(".nt-btn-launch").attributes("disabled")).toBeUndefined();
});

it("says why when the other Mac refuses the mark", async () => {
  mac.create = { stage: "failed", reason: "markInvalid" };
  await form("claude");
  await openMarkMenu();
  await typeInto("[data-testid=nt-mark] .smf-lbl input", "前端");
  await start();
  expect(wrapper!.text()).toContain("does not accept the mark of this task");
});

it("repeats a request that went unanswered under the same id, and asks anew once the mark has changed", async () => {
  mac.create = "unanswered";
  await form("claude");
  await openMarkMenu();
  await typeInto("[data-testid=nt-mark] .smf-lbl input", "前端");
  await start();
  expect(wrapper!.find("[data-testid=nt-launch-unknown]").exists()).toBe(true);
  await start();
  expect(created()).toHaveLength(2);
  const first = created()[0].body!.clientMsgId;
  expect(created()[1].body!.clientMsgId).toBe(first);
  // The other Mac may have started the first one, so another mark is another task and not the same one asked again.
  await openMarkMenu();
  await typeInto("[data-testid=nt-mark] .smf-lbl input", "后端");
  await start();
  expect(created()).toHaveLength(3);
  expect(created()[2].body!.clientMsgId).not.toBe(first);
  expect(created()[2].body).toMatchObject({ mark: { label: "后端" } });
});

it("freezes the automatic mark color so concurrent session-mark syncs never alter an unanswered retry's clientMsgId", async () => {
  mac.create = "unanswered";
  await form("claude");
  await openMarkMenu();
  // User enters a label without explicitly clicking a colour swatch (automatic freeMarkColor = red).
  await typeInto("[data-testid=nt-mark] .smf-lbl input", "发布");
  await start();
  const first = created()[0].body!;
  expect(first.mark).toMatchObject({ color: "red", label: "发布" });

  // Meanwhile another session claims "red" via store sync (simulating the timed-out launch syncing back).
  sessionMarks.value = { "claude:s-other": { glyph: "", color: "red", label: "发布", updatedAtMs: 1 } };
  await flushPromises();

  // Retrying MUST keep the frozen color and the exact same clientMsgId (never duplicate the remote task!).
  await start();
  expect(created()).toHaveLength(2);
  expect(created()[1].body!.clientMsgId).toBe(first.clientMsgId);
  expect(created()[1].body!.mark).toEqual(first.mark);
});

it("clears the automatic mark cleanly when the user erases the label without choosing a colour", async () => {
  await form("claude");
  await openMarkMenu();
  await typeInto("[data-testid=nt-mark] .smf-lbl input", "临时");
  await typeInto("[data-testid=nt-mark] .smf-lbl input", "");
  await start();
  expect(created()).toHaveLength(1);
  expect(created()[0].body).not.toHaveProperty("mark");
});
