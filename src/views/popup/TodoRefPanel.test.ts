import { flushPromises, mount } from "@vue/test-utils";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { i18n } from "../../i18n";
import type { TodoRefDetail } from "../../lib/types";
import TodoAttachmentList from "../todos/TodoAttachmentList.vue";
import TodoRefPanel from "./TodoRefPanel.vue";

const ipc = vi.hoisted(() => ({
  todosGetRef: vi.fn(),
  openTodos: vi.fn(async (..._args: unknown[]) => {}),
  todosAnswer: vi.fn(async (..._args: unknown[]) => {}),
  todosNote: vi.fn(async (..._args: unknown[]) => ({ id: "n" })),
  todosThreadRemove: vi.fn(async (..._args: unknown[]) => true),
  fileIconDataUrl: vi.fn(async () => null),
  openPath: vi.fn(async () => {}),
  previewAttachments: vi.fn(async () => {}),
  showAttachmentMenu: vi.fn(async () => {}),
  todoAttachmentThumbnail: vi.fn(async () => null),
}));
const events = vi.hoisted(() => ({ handlers: new Map<string, () => void>() }));
const locale = vi.hoisted(() => ({ widen: vi.fn(async (..._args: unknown[]) => {}) }));

vi.mock("../../lib/ipc", () => ipc);
vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(async (name: string, handler: () => void) => {
    events.handlers.set(name, handler);
    return () => events.handlers.delete(name);
  }),
}));
vi.mock("@tauri-apps/plugin-dialog", () => ({ open: vi.fn(async () => null) }));
vi.mock("@crabnebula/tauri-plugin-drag", () => ({ startDrag: vi.fn(async () => {}) }));
vi.mock("../../i18n", async (original) => ({
  ...(await original<typeof import("../../i18n")>()),
  widenLocaleToFull: locale.widen,
}));

const AGENT = { kind: "agent", agentKind: "cursor" } as const;

function pending(extra: Record<string, unknown> = {}): TodoRefDetail {
  return {
    project: "/project",
    threadTextMax: 4000,
    pending: {
      id: "t1",
      text: "ship the sidebar",
      createdAtMs: 1,
      thread: [
        { kind: "note", id: "n1", atMs: 1_000, by: AGENT, text: "Read the sidebar code first.", files: [] },
      ],
      waiting: null,
      ...extra,
    },
    done: null,
  };
}

function finished(extra: Record<string, unknown> = {}): TodoRefDetail {
  return {
    project: "/project",
    threadTextMax: 4000,
    pending: null,
    done: {
      id: "t1",
      text: "ship the sidebar",
      createdAtMs: 1,
      doneAtMs: Date.now() - 3 * 60_000,
      doneBy: "cursor",
      doneHow: "agent",
      thread: [
        { kind: "note", id: "n9", atMs: 2_000, by: AGENT, text: "Done: shipped in 1.2.", files: [] },
        {
          kind: "question",
          id: "q1",
          atMs: 1_500,
          by: AGENT,
          question: "Truncate long paths?",
          options: [{ text: "In the middle", recommended: true }],
          answer: null,
        },
      ],
      ...extra,
    },
  };
}

/** `ownerProject` is the project of the message that names the todo; the host that cannot tell passes none. */
async function render(detail: TodoRefDetail | null, ownerProject?: string) {
  ipc.todosGetRef.mockResolvedValue(detail);
  const wrapper = mount(TodoRefPanel, {
    props: { id: "t1", ownerProject, submitWithBareEnter: false },
    global: { plugins: [i18n] },
  });
  await flushPromises();
  return wrapper;
}

/** A todo with a question that waits for the person's answer. */
function askedSomething(): TodoRefDetail {
  return pending({
    thread: [
      { kind: "note", id: "n1", atMs: 1_000, by: AGENT, text: "Read the sidebar code first.", files: [] },
      {
        kind: "question",
        id: "q1",
        atMs: 1_500,
        by: AGENT,
        question: "Truncate long paths?",
        options: [{ text: "In the middle", recommended: true }],
        answer: null,
      },
    ],
  });
}

/** Every IPC command that changes a todo. */
function writes() {
  return [ipc.todosNote, ipc.todosAnswer, ipc.todosThreadRemove];
}

describe("TodoRefPanel", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    events.handlers.clear();
    i18n.global.locale.value = "zh";
  });

  it("shows the claimant's logo and full name apart from the creator", async () => {
    const wrapper = await render(pending({
      agentKind: "claude",
      claim: { agentKind: "codex", leaseUntilMs: Date.now() + 60_000 },
    }));
    const claim = wrapper.get(".td-detail-claim");
    expect(claim.get("[data-badge]").attributes("data-badge")).toBe("codex");
    expect(claim.text()).toBe("进行中 · Codex");
    expect(wrapper.get(".td-detail-source").text()).toBe("由 Claude Code 创建");
  });

  it("shows a pending todo with its thread and a box to write back", async () => {
    const wrapper = await render(pending());
    expect(ipc.todosGetRef).toHaveBeenCalledWith("t1", undefined);
    expect(wrapper.text()).toContain("ship the sidebar");
    expect(wrapper.text()).toContain("Read the sidebar code first.");
    expect(wrapper.find("textarea").exists()).toBe(true);
    // Hosted beside a message: the panel brings no close button of its own, the host has one.
    expect(wrapper.find(".td-detail-close").exists()).toBe(false);
  });

  it("asks for the full catalog the thread's words live in, and waits for it", async () => {
    let release!: () => void;
    locale.widen.mockImplementationOnce(() => new Promise<void>((resolve) => { release = resolve; }));
    ipc.todosGetRef.mockResolvedValue(pending());
    const wrapper = mount(TodoRefPanel, {
      props: { id: "t1", submitWithBareEnter: false },
      global: { plugins: [i18n] },
    });
    await flushPromises();
    expect(locale.widen).toHaveBeenCalledWith("zh");
    expect(wrapper.find(".td-detail").exists()).toBe(false);
    release();
    await flushPromises();
    expect(wrapper.find(".td-detail").exists()).toBe(true);
  });

  it("lists the todo's attachments above the thread", async () => {
    const wrapper = await render(
      pending({
        attachments: [
          {
            id: "a1",
            name: "spec.md",
            size: 10,
            isImage: false,
            sourcePath: "/x/spec.md",
            path: "/x/spec.md",
            storage: "reference",
            available: true,
          },
        ],
      }),
    );
    const list = wrapper.getComponent(TodoAttachmentList);
    expect(list.props("project")).toBe("/project");
    expect(list.props("todoId")).toBe("t1");
    expect(list.props("attachments")).toHaveLength(1);
    // Read only: what an Agent or the person attached is not removed from beside a message.
    expect(list.props("removable")).toBe(false);
  });

  it("follows the todo when it changes", async () => {
    const wrapper = await render(pending());
    const next = pending();
    next.pending!.thread = [
      ...next.pending!.thread!,
      { kind: "note", id: "n2", atMs: 2_000, by: { kind: "human" }, text: "Use the narrow variant.", files: [] },
    ];
    ipc.todosGetRef.mockResolvedValue(next);
    events.handlers.get("todos-updated")!();
    await flushPromises();
    expect(wrapper.text()).toContain("Use the narrow variant.");
  });

  it("keeps what it shows when a later read fails", async () => {
    const wrapper = await render(pending());
    ipc.todosGetRef.mockRejectedValue(new Error("boom"));
    const warn = vi.spyOn(console, "warn").mockImplementation(() => {});
    events.handlers.get("todos-updated")!();
    await flushPromises();
    expect(wrapper.text()).toContain("ship the sidebar");
    warn.mockRestore();
  });

  it("shows a finished todo as it was, who finished it, and cannot be written on", async () => {
    const wrapper = await render(finished());
    expect(wrapper.text()).toContain("ship the sidebar");
    expect(wrapper.text()).toContain("Done: shipped in 1.2.");
    expect(wrapper.get("[data-testid=todo-ref-done]").text()).toContain("Cursor");
    expect(wrapper.find("textarea").exists()).toBe(false);
    expect(wrapper.find(".td-item-remove").exists()).toBe(false);
    // A question nobody answered stays a question: no answer box, no pretence that it was answered.
    expect(wrapper.text()).toContain("Truncate long paths?");
    expect(wrapper.text()).toContain("未回答");
  });

  describe("a todo of another project than the message's (docs/specs/todo-collaboration.md I12)", () => {
    it("asks for the copy of the message's own project", async () => {
      await render(pending(), "/project");
      expect(ipc.todosGetRef).toHaveBeenCalledWith("t1", "/project");
    });

    it("lets the person reply on a todo of the message's own project", async () => {
      const wrapper = await render(askedSomething(), "/project");
      expect(wrapper.find("[data-testid=todo-ref-elsewhere]").exists()).toBe(false);

      await wrapper.get("textarea.td-composer-input").setValue("Use the narrow variant.");
      await wrapper.get(".td-composer-send").trigger("click");
      expect(ipc.todosNote).toHaveBeenCalledWith("/project", "t1", "Use the narrow variant.", []);

      await wrapper.get(".td-option-pick").trigger("click");
      await wrapper.get(".td-answer-send").trigger("click");
      expect(ipc.todosAnswer).toHaveBeenCalledWith("/project", "t1", "q1", ["In the middle"], null);

      await wrapper.get(".td-item-remove").trigger("click");
      await wrapper.get(".td-item-remove.confirm").trigger("click");
      expect(ipc.todosThreadRemove).toHaveBeenCalledWith("/project", "t1", "n1");
    });

    it("shows it and writes nothing on it", async () => {
      const wrapper = await render(askedSomething(), "/other-project");
      // It can be read: the words, the thread, the question that waits (with its choices), who wrote what.
      expect(wrapper.text()).toContain("ship the sidebar");
      expect(wrapper.text()).toContain("Read the sidebar code first.");
      expect(wrapper.text()).toContain("Truncate long paths?");
      expect(wrapper.text()).toContain("In the middle");
      expect(wrapper.text()).toContain("未回答");
      // And it says whose it is, with the way to its own project.
      expect(wrapper.get("[data-testid=todo-ref-elsewhere]").text()).toContain("project");
      // Nothing to write with: no note box, no answer box or button, nothing to take an item off with.
      expect(wrapper.find("textarea").exists()).toBe(false);
      expect(wrapper.find(".td-composer-send").exists()).toBe(false);
      expect(wrapper.find(".td-option-pick").exists()).toBe(false);
      expect(wrapper.find(".td-answer-send").exists()).toBe(false);
      expect(wrapper.find(".td-item-remove").exists()).toBe(false);
      // The way to the todo's own project stays.
      await wrapper.get(".todo-ref-open").trigger("click");
      expect(ipc.openTodos).toHaveBeenCalledWith("/project", "t1");
      for (const write of writes()) expect(write).not.toHaveBeenCalled();
    });

    it("is judged again when the message's project becomes known or changes", async () => {
      const wrapper = await render(pending());
      expect(wrapper.find("textarea").exists()).toBe(true);

      await wrapper.setProps({ ownerProject: "/other-project" });
      await flushPromises();
      expect(ipc.todosGetRef).toHaveBeenLastCalledWith("t1", "/other-project");
      expect(wrapper.find("textarea").exists()).toBe(false);

      await wrapper.setProps({ ownerProject: "/project" });
      await flushPromises();
      expect(wrapper.find("textarea").exists()).toBe(true);
    });

    it("leaves a host that cannot tell its project as it was", async () => {
      for (const unknown of [undefined, ""]) {
        const wrapper = await render(pending(), unknown);
        expect(wrapper.find("textarea").exists()).toBe(true);
        expect(wrapper.find("[data-testid=todo-ref-elsewhere]").exists()).toBe(false);
      }
    });

    it("shows a finished todo read only whichever project it is of", async () => {
      const own = await render(finished(), "/project");
      expect(own.find("[data-testid=todo-ref-elsewhere]").exists()).toBe(false);
      expect(own.find("textarea").exists()).toBe(false);
      const other = await render(finished(), "/other-project");
      expect(other.find("[data-testid=todo-ref-elsewhere]").exists()).toBe(true);
      expect(other.find("textarea").exists()).toBe(false);
      for (const write of writes()) expect(write).not.toHaveBeenCalled();
    });
  });

  it("says so when the todo is not here", async () => {
    const wrapper = await render(null);
    expect(wrapper.text()).toContain("找不到这条待办");
    expect(wrapper.find("textarea").exists()).toBe(false);
  });

  it("opens the todo window on the referenced todo", async () => {
    const wrapper = await render(pending());
    await wrapper.get(".todo-ref-open").trigger("click");
    expect(ipc.openTodos).toHaveBeenCalledWith("/project", "t1");
  });

  it("keeps a paste in the note box away from the popup", async () => {
    const wrapper = await render(pending());
    const seen = vi.fn();
    const outer = document.createElement("div");
    document.body.appendChild(outer);
    outer.appendChild(wrapper.element);
    outer.addEventListener("paste", seen);
    wrapper.get("textarea").element.dispatchEvent(new Event("paste", { bubbles: true }));
    expect(seen).not.toHaveBeenCalled();
    outer.remove();
  });

  it("releases its event listener when it goes away", async () => {
    const wrapper = await render(pending());
    expect(events.handlers.has("todos-updated")).toBe(true);
    wrapper.unmount();
    expect(events.handlers.has("todos-updated")).toBe(false);
  });
});
