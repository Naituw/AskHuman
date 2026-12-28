import { flushPromises, mount } from "@vue/test-utils";
import { open as openDialog } from "@tauri-apps/plugin-dialog";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { i18n } from "../../i18n";
import { dispatchNestedFileDrop } from "../../lib/useFileDropZone";
import type { TodoEntry, TodoThreadItem } from "../../lib/types";
import TodoThreadPanel from "./TodoThreadPanel.vue";

const ipc = vi.hoisted(() => ({
  todosAnswer: vi.fn(async (..._args: unknown[]) => {}),
  todosNote: vi.fn(async (..._args: unknown[]) => ({ id: "t1" })),
  todosThreadRemove: vi.fn(async (..._args: unknown[]) => true),
  localImageCreateScope: vi.fn(async () => "scope-1"),
  localImageRead: vi.fn(async () => { throw new Error("no preview in test"); }),
  localImageRevokeScope: vi.fn(async () => {}),
}));

vi.mock("../../lib/ipc", () => ipc);
vi.mock("@tauri-apps/plugin-dialog", () => ({
  open: vi.fn(async (): Promise<string[] | null> => null),
}));

const AGENT = { kind: "agent", agentKind: "cursor" } as const;
const HUMAN = { kind: "human" } as const;

const agentNote: TodoThreadItem = {
  kind: "note",
  id: "n1",
  atMs: 1_000,
  by: AGENT,
  text: "Read the sidebar code first.",
  files: [],
};
const humanNote: TodoThreadItem = {
  kind: "note",
  id: "n2",
  atMs: 2_000,
  by: HUMAN,
  text: "Thanks, see my sketch.",
  files: [{ id: "f1", name: "sketch.png", size: 100 }],
};
const openQuestion: TodoThreadItem = {
  kind: "question",
  id: "q1",
  atMs: 3_000,
  by: AGENT,
  question: "Truncate long paths?",
  options: [
    { text: "In the middle", recommended: true },
    { text: "Wrap them", recommended: false },
  ],
  answer: null,
};

function entry(thread: TodoThreadItem[], extra: Partial<TodoEntry> = {}): TodoEntry {
  const open = thread.find((item) => item.kind === "question" && !item.answer);
  return {
    id: "t1",
    text: "ship the sidebar",
    createdAtMs: 1,
    thread,
    waiting:
      open && open.kind === "question"
        ? { itemId: open.id, askedAtMs: open.atMs, question: open.question, open: 1 }
        : null,
    ...extra,
  };
}

function render(todo: TodoEntry, props: Record<string, unknown> = {}) {
  return mount(TodoThreadPanel, {
    props: {
      project: "/project",
      entry: todo,
      textMax: 4000,
      submitWithBareEnter: false,
      submitKeyLabel: "Ctrl+Enter",
      claimLabel: null,
      agentLabel: (kind?: string | null) => (kind ? `agent:${kind}` : ""),
      relativeTime: () => "moments ago",
      absoluteTime: (ms: number) => `at ${ms}`,
      ...props,
    },
    global: { plugins: [i18n] },
  });
}

describe("TodoThreadPanel", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    i18n.global.locale.value = "zh";
  });

  it("lays the thread out oldest first and names who wrote what", async () => {
    const wrapper = render(entry([agentNote, humanNote, openQuestion]));
    const items = wrapper.findAll(".td-item");
    expect(items.map((item) => item.attributes("data-item-id"))).toEqual(["n1", "n2", "q1"]);
    expect(items[0].get(".td-item-who").text()).toBe("agent:cursor");
    expect(items[1].get(".td-item-who").text()).toBe("你");
    expect(items[1].text()).toContain("sketch.png");
    expect(items[2].classes()).toContain("open");
    expect(items[2].text()).toContain("Truncate long paths?");
    expect(wrapper.get(".td-waiting-tag").text()).toBe("等你回复");
    expect(wrapper.get(".td-item-time").attributes("title")).toBe("at 1000");
    wrapper.unmount();
  });

  it("says what to do with an empty thread", () => {
    const wrapper = render(entry([]));
    expect(wrapper.get(".td-thread-empty").text()).toContain("写下想法");
    expect(wrapper.find(".td-waiting-tag").exists()).toBe(false);
    wrapper.unmount();
  });

  it("answers with a picked option and the person's own words", async () => {
    const wrapper = render(entry([openQuestion]));
    await wrapper.findAll(".td-option-pick")[1].trigger("click");
    await wrapper.get(".td-answer-input").setValue("  because it fits  ");
    await wrapper.get(".td-answer-send").trigger("click");
    await flushPromises();
    expect(ipc.todosAnswer).toHaveBeenCalledWith("/project", "t1", "q1", ["Wrap them"], "because it fits");
    expect(wrapper.emitted("changed")).toHaveLength(1);
    wrapper.unmount();
  });

  it("answers with words alone when the question has no options", async () => {
    const free: TodoThreadItem = { ...openQuestion, id: "q2", options: [] };
    const wrapper = render(entry([free]));
    expect(wrapper.find(".td-option-pick").exists()).toBe(false);
    await wrapper.get(".td-answer-input").setValue("both, please");
    await wrapper.get(".td-answer-send").trigger("click");
    await flushPromises();
    expect(ipc.todosAnswer).toHaveBeenCalledWith("/project", "t1", "q2", [], "both, please");
    wrapper.unmount();
  });

  it("keeps Answer off until something is chosen or written, one choice at a time", async () => {
    const wrapper = render(entry([openQuestion]));
    const send = wrapper.get(".td-answer-send");
    expect(send.attributes("disabled")).toBeDefined();
    const [first, second] = wrapper.findAll(".td-option-pick");
    await first.trigger("click");
    expect(send.attributes("disabled")).toBeUndefined();
    await second.trigger("click");
    expect(first.attributes("aria-pressed")).toBe("false");
    expect(second.attributes("aria-pressed")).toBe("true");
    await second.trigger("click");
    expect(second.attributes("aria-pressed")).toBe("false");
    expect(send.attributes("disabled")).toBeDefined();
    await wrapper.get(".td-answer-input").setValue("just words");
    expect(send.attributes("disabled")).toBeUndefined();
    wrapper.unmount();
  });

  it("marks the recommended option", () => {
    const wrapper = render(entry([openQuestion]));
    const options = wrapper.findAll(".td-option-pick");
    expect(options[0].find(".td-option-rec").text()).toBe("推荐");
    expect(options[1].find(".td-option-rec").exists()).toBe(false);
    wrapper.unmount();
  });

  it("shows an answered question as history with the chosen option marked", () => {
    const answered: TodoThreadItem = {
      ...openQuestion,
      answer: { atMs: 4_000, by: HUMAN, selected: ["Wrap them"], text: "ok" },
    };
    const wrapper = render(entry([answered]));
    expect(wrapper.find(".td-ask").exists()).toBe(false);
    expect(wrapper.find(".td-waiting-tag").exists()).toBe(false);
    expect(wrapper.findAll(".td-option.chosen").map((node) => node.text())).toEqual(["Wrap them"]);
    expect(wrapper.get(".td-answer").text()).toContain("你 已回答");
    expect(wrapper.get(".td-answer-text").text()).toBe("ok");
    wrapper.unmount();
  });

  it("sends a note with the submit shortcut and empties the box", async () => {
    const wrapper = render(entry([]));
    const box = wrapper.get<HTMLTextAreaElement>(".td-composer-input");
    await box.setValue("  hello  ");
    await box.trigger("keydown", { key: "Enter", ctrlKey: true });
    await flushPromises();
    expect(ipc.todosNote).toHaveBeenCalledWith("/project", "t1", "hello", []);
    expect(box.element.value).toBe("");
    expect(wrapper.emitted("changed")).toHaveLength(1);
    wrapper.unmount();
  });

  it("does not send on a bare Enter unless that is the configured shortcut", async () => {
    const plain = render(entry([]));
    await plain.get(".td-composer-input").setValue("hello");
    await plain.get(".td-composer-input").trigger("keydown", { key: "Enter" });
    expect(ipc.todosNote).not.toHaveBeenCalled();
    plain.unmount();

    const bare = render(entry([]), { submitWithBareEnter: true });
    const box = bare.get(".td-composer-input");
    await box.setValue("hello");
    await box.trigger("keydown", { key: "Enter", shiftKey: true });
    expect(ipc.todosNote).not.toHaveBeenCalled();
    await box.trigger("keydown", { key: "Enter" });
    await flushPromises();
    expect(ipc.todosNote).toHaveBeenCalledWith("/project", "t1", "hello", []);
    bare.unmount();
  });

  it("will not send an empty note", async () => {
    const wrapper = render(entry([]));
    expect(wrapper.get(".td-composer-send").attributes("disabled")).toBeDefined();
    await wrapper.get(".td-composer-input").setValue("   ");
    expect(wrapper.get(".td-composer-send").attributes("disabled")).toBeDefined();
    wrapper.unmount();
  });

  it("attaches the chosen files to the note", async () => {
    vi.mocked(openDialog).mockResolvedValueOnce(["/a/b.txt", "/a/c.png"]);
    const wrapper = render(entry([]));
    await wrapper.get(".td-composer-attach").trigger("click");
    await flushPromises();
    expect(wrapper.findAll(".reply-file .rf-name").map((node) => node.text())).toEqual(["b.txt", "c.png"]);
    await wrapper.get(".td-composer-input").setValue("see files");
    await wrapper.get(".td-composer-send").trigger("click");
    await flushPromises();
    expect(ipc.todosNote).toHaveBeenCalledWith("/project", "t1", "see files", ["/a/b.txt", "/a/c.png"]);
    expect(wrapper.find(".reply-file").exists()).toBe(false);
    wrapper.unmount();
  });

  it("keeps the draft and says why when a note cannot be saved", async () => {
    ipc.todosNote.mockRejectedValueOnce("the thread is full");
    const wrapper = render(entry([]));
    const box = wrapper.get<HTMLTextAreaElement>(".td-composer-input");
    await box.setValue("hello");
    await wrapper.get(".td-composer-send").trigger("click");
    await flushPromises();
    expect(wrapper.get(".td-thread-error").text()).toContain("the thread is full");
    expect(box.element.value).toBe("hello");
    expect(wrapper.emitted("changed")).toBeUndefined();
    wrapper.unmount();
  });

  it("asks twice before taking an item off the thread", async () => {
    const wrapper = render(entry([agentNote]));
    const remove = wrapper.get(".td-item-remove");
    await remove.trigger("click");
    expect(ipc.todosThreadRemove).not.toHaveBeenCalled();
    expect(remove.text()).toBe("确认删除");
    await remove.trigger("click");
    await flushPromises();
    expect(ipc.todosThreadRemove).toHaveBeenCalledWith("/project", "t1", "n1");
    expect(wrapper.emitted("changed")).toHaveLength(1);
    wrapper.unmount();
  });

  it("drops the delete confirmation when the person clicks elsewhere", async () => {
    const wrapper = render(entry([agentNote]));
    await wrapper.get(".td-item-remove").trigger("click");
    expect(wrapper.get(".td-item-remove").classes()).toContain("confirm");
    await wrapper.get(".td-detail-head").trigger("click");
    expect(wrapper.get(".td-item-remove").classes()).not.toContain("confirm");
    wrapper.unmount();
  });

  describe("hosted beside a message", () => {
    function renderEmbedded(todo: TodoEntry, props: Record<string, unknown> = {}) {
      return mount(TodoThreadPanel, {
        props: {
          project: "/project", entry: todo, textMax: 4000, submitWithBareEnter: false, submitKeyLabel: "Ctrl+Enter",
          claimLabel: null, agentLabel: (kind?: string | null) => (kind ? `agent:${kind}` : ""),
          relativeTime: () => "moments ago", absoluteTime: (ms: number) => `at ${ms}`, embedded: true, ...props,
        },
        slots: {
          actions: '<button class="host-action">open elsewhere</button>',
          before: '<p class="host-before">attachments here</p>',
        },
        global: { plugins: [i18n] },
      });
    }

    it("leaves the close button to the host and gives it the header's corner", () => {
      const wrapper = renderEmbedded(entry([agentNote]));
      expect(wrapper.find(".td-detail-close").exists()).toBe(false);
      expect(wrapper.get(".td-detail-head .host-action").text()).toBe("open elsewhere");
      expect(wrapper.get(".td-detail").classes()).toContain("embedded");
      wrapper.unmount();
    });

    it("puts what the host adds on top of the thread", () => {
      const wrapper = renderEmbedded(entry([agentNote]));
      const thread = wrapper.get("[data-testid=thread]");
      expect(thread.element.firstElementChild?.className).toBe("host-before");
      wrapper.unmount();
    });

    it("does not offer the host's slots in the todo window", () => {
      const wrapper = renderEmbedded(entry([agentNote]), { embedded: false });
      expect(wrapper.find(".host-action").exists()).toBe(false);
      expect(wrapper.find(".td-detail-close").exists()).toBe(true);
      wrapper.unmount();
    });
  });

  describe("read only", () => {
    it("shows the thread of a finished todo without a box to write in or a way to delete", () => {
      const wrapper = render(entry([agentNote, humanNote]), { readonly: true });
      expect(wrapper.text()).toContain("Read the sidebar code first.");
      expect(wrapper.text()).toContain("Thanks, see my sketch.");
      expect(wrapper.find(".td-composer").exists()).toBe(false);
      expect(wrapper.find(".td-item-remove").exists()).toBe(false);
      wrapper.unmount();
    });

    it("shows a question nobody answered as asked, without a way to answer it", () => {
      const wrapper = render(entry([openQuestion]), { readonly: true });
      expect(wrapper.text()).toContain("Truncate long paths?");
      expect(wrapper.findAll(".td-option").map((option) => option.text())).toEqual(["In the middle", "Wrap them"]);
      expect(wrapper.find(".td-ask").exists()).toBe(false);
      expect(wrapper.find(".td-answer-send").exists()).toBe(false);
      expect(wrapper.get(".td-unanswered").text()).toBe("未回答");
      wrapper.unmount();
    });

    it("does not invite a note on a finished todo that has none", () => {
      const wrapper = render(entry([]), { readonly: true });
      expect(wrapper.find(".td-thread-empty").exists()).toBe(false);
      wrapper.unmount();
    });
  });

  it("closes from the header and shows the claim and the reminder mark there", async () => {
    const wrapper = render(entry([], { reminderOnly: true }), { claimLabel: "进行中 · Cursor" });
    expect(wrapper.get(".td-detail-claim").text()).toBe("进行中 · Cursor");
    expect(wrapper.get(".td-detail-reminder").text()).toBe("仅提醒我");
    await wrapper.get(".td-detail-close").trigger("click");
    expect(wrapper.emitted("close")).toHaveLength(1);
    wrapper.unmount();
  });

  it("accepts dropped files with drag-over highlight and pasted images on the thread composer", async () => {
    const wrapper = render(entry([]));
    await flushPromises();
    const composer = wrapper.get(".td-composer");
    try {
      dispatchNestedFileDrop(composer.element, { type: "over" });
      await flushPromises();
      expect(composer.classes()).toContain("is-drop-target");

      dispatchNestedFileDrop(composer.element, { type: "drop", paths: ["/a/dragged.log"] });
      await flushPromises();
      expect(composer.classes()).not.toContain("is-drop-target");
      expect(wrapper.findAll(".reply-file .rf-name").map((node) => node.text())).toEqual(["dragged.log"]);

      const png = new File(["img"], "clip.png", { type: "image/png" });
      const pasteEvent = new Event("paste", { bubbles: true, cancelable: true }) as ClipboardEvent;
      Object.defineProperty(pasteEvent, "clipboardData", {
        value: { items: [{ kind: "file", type: "image/png", getAsFile: () => png }] },
      });
      composer.element.dispatchEvent(pasteEvent);
      await vi.waitFor(() => expect(wrapper.findAll(".thumb")).toHaveLength(1));

      await wrapper.get(".td-composer-input").setValue("with pasted image");
      await wrapper.get(".td-composer-send").trigger("click");
      await flushPromises();
      expect(ipc.todosNote).toHaveBeenCalledWith(
        "/project",
        "t1",
        "with pasted image",
        ["/a/dragged.log"],
        [expect.objectContaining({ mediaType: "image/png", filename: "clip.png" })],
      );
    } finally {
      wrapper.unmount();
    }
  });
});
