import { flushPromises, mount } from "@vue/test-utils";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { i18n } from "../i18n";
import { absoluteTimeLabel } from "../lib/relativeTime";
import TodosView from "./TodosView.vue";
import { ALL_KEY } from "./todos/todoProjects";
import { open as openDialog } from "@tauri-apps/plugin-dialog";

const ipc = vi.hoisted(() => ({
  openNewTask: vi.fn(async () => {}),
  openPath: vi.fn(async (_path?: string) => {}),
  readImageDataUrl: vi.fn(async () => "data:image/png;base64,cGF0aA=="),
  localImageCreateScope: vi.fn(async () => "todo-scope"),
  localImagePrepare: vi.fn(async (_scope: string, path: string) => ({ token: path, width: 10, height: 10 })),
  localImageReleaseAsset: vi.fn(async () => {}),
  localImageReleaseScope: vi.fn(async () => {}),
  openSettings: vi.fn(async (_tab?: string) => {}),
  todoSyncStatus: vi.fn(async (): Promise<Record<string, unknown>> => ({ supported: false, enabled: false })),
  todoSyncTouch: vi.fn(async () => {}),
  todoSyncHistoryCount: vi.fn(async (_project?: string): Promise<number | null> => null),
  todoSyncResume: vi.fn(async () => ({})),
  todoSyncProjects: vi.fn(async (): Promise<unknown[]> => []),
  todoSyncProjectDetails: vi.fn(
    async (_project?: string): Promise<Record<string, unknown>> => ({
      createdOn: {},
      doneOn: {},
      attachments: {},
    })
  ),
  todoSyncRemoveProject: vi.fn(async (_project?: string) => 0),
  todosAdd: vi.fn(async () => ({ id: "created" })),
  todosClear: vi.fn(async () => {}),
  todosAllPending: vi.fn(async (): Promise<unknown[]> => []),
  todosComplete: vi.fn(async (_project?: string, _id?: string) => {}),
  todosHistory: vi.fn(async (_project?: string): Promise<unknown[]> => []),
  todosHistoryClear: vi.fn(async () => {}),
  todosInit: vi.fn(async (): Promise<Record<string, unknown>> => ({
    theme: "system",
    lang: "zh",
    popupSubmitKey: "cmdEnter",
    newTaskSupported: false,
  })),
  todosList: vi.fn(async (_project?: string): Promise<unknown[]> => []),
  todosProjects: vi.fn(async (): Promise<unknown[]> => [
    { key: "/project", name: "project", count: 0, history: 0, section: "recent" },
  ]),
  todosProjectsEnriched: vi.fn(async (): Promise<unknown[]> => [
    { key: "/project", name: "project", count: 0, history: 0, section: "recent" },
  ]),
  todosReleaseClaim: vi.fn(async (_project?: string, _id?: string) => true),
  todosNote: vi.fn(async (..._args: unknown[]) => ({ id: "t1" })),
  todosAnswer: vi.fn(async (..._args: unknown[]) => {}),
  todosThreadRemove: vi.fn(async (..._args: unknown[]) => true),
  todosSetReminderOnly: vi.fn(
    async (_project?: string, _id?: string, _reminderOnly?: boolean) => true
  ),
  todosRemove: vi.fn(async () => {}),
  todosReorder: vi.fn(async () => {}),
  todosRestore: vi.fn(async () => {}),
  todosAttachPastedImages: vi.fn(async () => ({ id: "updated" })),
  todosUpdate: vi.fn(async () => ({ id: "updated" })),
  todosUpdateAttachments: vi.fn(async () => ({ id: "updated" })),
  fileIconDataUrl: vi.fn(async () => null),
  previewAttachments: vi.fn(async () => {}),
  showAttachmentMenu: vi.fn(async () => {}),
  todoAttachmentThumbnail: vi.fn(async () => null),
}));

const tauriEvents = vi.hoisted(() => ({
  listeners: new Map<string, (event: { payload: unknown }) => void>(),
  dragDrop: null as null | ((event: { payload: { type: string; position: { x: number; y: number }; paths: string[] } }) => void),
}));

vi.mock("../lib/ipc", () => ipc);
vi.mock("@tauri-apps/api/core", () => ({
  convertFileSrc: (token: string, scheme: string) => `${scheme}://localhost/${token}`,
}));
vi.mock("../lib/theme", () => ({
  applyTheme: vi.fn(),
  fileToDataUrl: vi.fn(async () => "data:image/png;base64,cG5n"),
}));
vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(
    async (name: string, handler: (event: { payload: unknown }) => void) => {
      tauriEvents.listeners.set(name, handler);
      return () => tauriEvents.listeners.delete(name);
    }
  ),
}));
vi.mock("@tauri-apps/api/webview", () => ({
  getCurrentWebview: () => ({
    onDragDropEvent: vi.fn(async (handler: typeof tauriEvents.dragDrop) => {
      tauriEvents.dragDrop = handler;
      return () => {
        tauriEvents.dragDrop = null;
      };
    }),
  }),
}));
vi.mock("@tauri-apps/plugin-dialog", () => ({ open: vi.fn(async (): Promise<string[] | null> => null) }));
vi.mock("@crabnebula/tauri-plugin-drag", () => ({
  startDrag: vi.fn(async () => {}),
}));

function pasteEvent(items: DataTransferItemList): Event {
  const event = new Event("paste", { bubbles: true, cancelable: true });
  Object.defineProperty(event, "clipboardData", { value: { items } });
  return event;
}

describe("TodosView new-todo clipboard attachments", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    tauriEvents.listeners.clear();
    i18n.global.locale.value = "zh";
    window.history.replaceState(null, "", "?" + new URLSearchParams({ project: "/project" }));
  });

  afterEach(() => {
    window.history.replaceState(null, "", "/");
    document.body.innerHTML = "";
  });

  it("keeps text paste native and submits pasted images with the new todo", async () => {
    const wrapper = mount(TodosView, {
      attachTo: document.body,
      global: { plugins: [i18n] },
    });
    await flushPromises();
    const input = wrapper.get<HTMLTextAreaElement>(".td-input");

    const textItems = {
      0: { kind: "string", type: "text/plain", getAsFile: () => null },
      length: 1,
    } as unknown as DataTransferItemList;
    const textPaste = pasteEvent(textItems);
    input.element.dispatchEvent(textPaste);
    expect(textPaste.defaultPrevented).toBe(false);

    const png = new File(["png"], "capture.png", { type: "image/png" });
    const imageItems = {
      0: { kind: "file", type: "image/png", getAsFile: () => png },
      length: 1,
    } as unknown as DataTransferItemList;
    const imagePaste = pasteEvent(imageItems);
    input.element.dispatchEvent(imagePaste);
    await flushPromises();

    expect(imagePaste.defaultPrevented).toBe(true);
    expect(wrapper.get(".thumb").attributes("title")).toBe("capture.png");
    expect(wrapper.get(".thumb img").attributes("src")).toBe(
      "data:image/png;base64,cG5n"
    );
    await wrapper.get(".thumb .remove").trigger("click");
    expect(wrapper.find(".thumb").exists()).toBe(false);

    input.element.dispatchEvent(pasteEvent(imageItems));
    await flushPromises();
    await wrapper.get(".thumb img").trigger("error");
    expect(wrapper.find(".thumb svg").exists()).toBe(true);

    await input.setValue("Create from clipboard");
    await wrapper.get(".td-btn-add").trigger("click");
    await flushPromises();

    expect(ipc.todosAdd).toHaveBeenCalledWith(
      "/project",
      "Create from clipboard",
      [],
      [
        {
          data: "data:image/png;base64,cG5n",
          mediaType: "image/png",
          filename: "capture.png",
        },
      ]
    );
    expect(wrapper.find(".thumb").exists()).toBe(false);
    expect(input.element.value).toBe("");
    wrapper.unmount();
  });

  it("requires a second click before removing a stored attachment", async () => {
    ipc.todosList.mockResolvedValueOnce([
      {
        id: "todo-1",
        text: "Keep this attachment safe",
        createdAtMs: Date.now(),
        attachments: [
          {
            id: "attachment-1",
            name: "capture.png",
            size: 1024,
            isImage: true,
            sourcePath: "/source/capture.png",
            path: "/managed/capture.png",
            storage: "managed",
            available: true,
          },
        ],
      },
    ]);
    const wrapper = mount(TodosView, {
      attachTo: document.body,
      global: { plugins: [i18n] },
    });
    await flushPromises();

    await wrapper.get(".todo-attachments-summary").trigger("click");
    await wrapper.get(".todo-attachment-remove").trigger("click");
    expect(ipc.todosUpdateAttachments).not.toHaveBeenCalled();
    expect(wrapper.get(".todo-attachment-remove-confirm").text()).toBe("确认删除");

    await wrapper.get(".todo-attachment-remove-confirm").trigger("click");
    await flushPromises();
    expect(ipc.todosUpdateAttachments).toHaveBeenCalledWith(
      "/project",
      "todo-1",
      [],
      ["attachment-1"]
    );
    wrapper.unmount();
  });

  it("submits selected image paths and retains a file chip after a display decoding error", async () => {
    vi.mocked(openDialog).mockResolvedValueOnce(["/tmp/a.png", "/tmp/b.png"]);
    const wrapper = mount(TodosView, { attachTo: document.body, global: { plugins: [i18n] } });
    await flushPromises();
    await wrapper.get(".td-attach-picker").trigger("click");
    await flushPromises();
    expect(wrapper.findAll(".thumb img").map(img => img.attributes("src"))).toEqual([
      "askhuman-image://localhost//tmp/a.png", "askhuman-image://localhost//tmp/b.png",
    ]);
    expect(ipc.readImageDataUrl).not.toHaveBeenCalled();
    expect(ipc.localImagePrepare).toHaveBeenCalledWith("todo-scope", "/tmp/a.png", undefined, undefined, true);
    await wrapper.findAll(".thumb img")[0].trigger("error");
    await flushPromises();
    expect(wrapper.findAll(".thumb")).toHaveLength(1);
    expect(wrapper.get(".reply-files").text()).toContain("a.png");
    expect(ipc.localImageReleaseAsset).toHaveBeenCalledWith("todo-scope", "/tmp/a.png");
    await wrapper.get(".td-input").setValue("Use original paths");
    await wrapper.get(".td-btn-add").trigger("click");
    await flushPromises();
    expect(ipc.todosAdd).toHaveBeenCalledWith("/project", "Use original paths", ["/tmp/a.png", "/tmp/b.png"], []);
    expect(ipc.localImageReleaseScope).toHaveBeenCalledWith("todo-scope");
    wrapper.unmount();
  });

  it("syncs the attachment highlight from the window-level Quick Look event", async () => {
    const storedAttachment = (id: string) => ({
      id,
      name: `${id}.pdf`,
      size: 1024,
      isImage: false,
      sourcePath: `/source/${id}.pdf`,
      path: `/managed/${id}.pdf`,
      storage: "managed",
      available: true,
    });
    ipc.todosList.mockResolvedValueOnce([
      {
        id: "todo-preview",
        text: "Preview attachments",
        createdAtMs: Date.now(),
        attachments: [storedAttachment("first"), storedAttachment("second")],
      },
    ]);
    const wrapper = mount(TodosView, {
      attachTo: document.body,
      global: { plugins: [i18n] },
    });
    await flushPromises();
    await wrapper.get(".todo-attachments-summary").trigger("click");
    const rows = wrapper.findAll(".todo-attachment");
    await rows[0].trigger("click");
    await rows[0].trigger("keydown", { key: " " });

    expect(ipc.previewAttachments).toHaveBeenCalledWith(
      ["/managed/first.pdf", "/managed/second.pdf"],
      0
    );
    tauriEvents.listeners.get("preview-index")?.({ payload: 1 });
    await flushPromises();

    expect(wrapper.findAll(".todo-attachment")[0].classes()).not.toContain("selected");
    expect(wrapper.findAll(".todo-attachment")[1].classes()).toContain("selected");
    wrapper.unmount();
  });
});

// ===== Sidebar navigation and the "All todos" view (spec todo-sync §9) =====

const A = "/Users/me/a";
const B = "/Users/me/b";
const C = "/Users/me/c";

function todo(id: string, text: string) {
  return { id, text, createdAtMs: Date.now() - 60_000 };
}

/** Two projects with todos (a: 2, b: 1) and one recent project; the home directory is /Users/me. */
function useWorkspace(): void {
  const projects = [
    { key: A, name: "a", count: 2, history: 0, section: "withTodos" },
    { key: B, name: "b", count: 1, history: 0, section: "withTodos" },
    { key: C, name: "c", count: 0, history: 0, section: "recent" },
  ];
  ipc.todosProjects.mockImplementation(async () => projects);
  ipc.todosProjectsEnriched.mockImplementation(async () => projects);
  ipc.todosList.mockImplementation(async (project?: string) =>
    project === A
      ? [todo("a1", "alpha one"), todo("a2", "alpha two")]
      : project === B
        ? [todo("b1", "bravo one")]
        : []
  );
  // Deliberately not in sidebar order: the view must order the groups like the sidebar.
  ipc.todosAllPending.mockImplementation(async () => [
    { key: B, entries: [todo("b1", "bravo one")] },
    { key: A, entries: [todo("a1", "alpha one"), todo("a2", "alpha two")] },
  ]);
  ipc.todosInit.mockImplementation(async () => ({
    theme: "system",
    lang: "zh",
    popupSubmitKey: "cmdEnter",
    newTaskSupported: false,
    home: "/Users/me",
  }));
}

describe("TodosView sidebar", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    tauriEvents.listeners.clear();
    i18n.global.locale.value = "zh";
    // jsdom has no layout, hence no scrollIntoView.
    Element.prototype.scrollIntoView = vi.fn();
    useWorkspace();
    window.history.replaceState(null, "", "?" + new URLSearchParams({ project: A }));
  });

  afterEach(() => {
    vi.useRealTimers();
    window.history.replaceState(null, "", "/");
    document.body.innerHTML = "";
  });

  async function open(project?: string | null) {
    if (project !== undefined) {
      window.history.replaceState(
        null,
        "",
        project ? "?" + new URLSearchParams({ project }) : "/"
      );
    }
    const wrapper = mount(TodosView, { attachTo: document.body, global: { plugins: [i18n] } });
    await flushPromises();
    return wrapper;
  }

  const rowTexts = (wrapper: Awaited<ReturnType<typeof open>>) =>
    wrapper.findAll(".td-row .td-text").map((node) => node.text());

  it("lists the projects in the sidebar and describes the selected one in the header", async () => {
    const wrapper = await open();
    expect(
      wrapper.findAll("[role=option]").map((node) => node.attributes("data-key"))
    ).toEqual([ALL_KEY, A, B, C]);
    expect(wrapper.get(".td-project").text()).toBe("a");
    expect(wrapper.get(".td-path").text()).toBe("~/a");
    expect(rowTexts(wrapper)).toEqual(["alpha one", "alpha two"]);
    expect(wrapper.find("select").exists()).toBe(false);
    wrapper.unmount();
  });

  it("switches the todo list when another project is picked", async () => {
    const wrapper = await open();
    await wrapper.get(`[data-key="${B}"]`).trigger("click");
    await flushPromises();
    expect(ipc.todosList).toHaveBeenCalledWith(B);
    expect(wrapper.get(".td-project").text()).toBe("b");
    expect(rowTexts(wrapper)).toEqual(["bravo one"]);
    expect(wrapper.get(`[data-key="${B}"]`).attributes("aria-selected")).toBe("true");
    wrapper.unmount();
  });

  it("narrows the sidebar with the search box", async () => {
    const wrapper = await open();
    await wrapper.get(".td-side-input").setValue("b");
    expect(
      wrapper.findAll("[role=option]").map((node) => node.attributes("data-key"))
    ).toEqual([ALL_KEY, B]);
    wrapper.unmount();
  });

  it("selects the pending todo from the URL and opens its thread", async () => {
    const url = window.location.href;
    window.history.replaceState(null, "", "?" + new URLSearchParams({ project: B, todo: "b1" }));
    try {
      const wrapper = await open();
      expect(wrapper.get(".td-project").text()).toBe("b");
      expect(wrapper.get(".td-row.selected .td-text").text()).toBe("bravo one");
      expect(wrapper.get(".td-detail-todo").text()).toBe("bravo one");
      wrapper.unmount();
    } finally {
      window.history.replaceState(null, "", url);
    }
  });

  it("switches projects and opens the requested todo's thread on an event", async () => {
    const wrapper = await open();
    tauriEvents.listeners.get("todos-goto-project")?.({ payload: { project: B, todo: "b1" } });
    await flushPromises();
    expect(wrapper.get(".td-project").text()).toBe("b");
    expect(wrapper.get(".td-row.selected .td-text").text()).toBe("bravo one");
    expect(wrapper.get(".td-detail-todo").text()).toBe("bravo one");
    wrapper.unmount();
  });

  it("only switches projects when the requested todo is no longer pending", async () => {
    const wrapper = await open();
    await wrapper.get(".td-thread-chip").trigger("click");
    tauriEvents.listeners.get("todos-goto-project")?.({ payload: { project: B, todo: "gone" } });
    await flushPromises();
    expect(wrapper.get(".td-project").text()).toBe("b");
    expect(wrapper.find(".td-row.selected").exists()).toBe(false);
    expect(wrapper.find(".td-detail").exists()).toBe(false);
    wrapper.unmount();
  });

  it("preselects the project of the todos-goto-project event", async () => {
    const wrapper = await open();
    tauriEvents.listeners.get("todos-goto-project")?.({ payload: C });
    await flushPromises();
    expect(wrapper.get(".td-project").text()).toBe("c");
    expect(wrapper.get(`[data-key="${C}"]`).attributes("aria-selected")).toBe("true");
    wrapper.unmount();
  });

  it("shows every project's pending todos in All, ordered like the sidebar", async () => {
    const wrapper = await open();
    await wrapper.get(`[data-key="${ALL_KEY}"]`).trigger("click");
    await flushPromises();
    expect(ipc.todosAllPending).toHaveBeenCalledTimes(1);
    expect(wrapper.get(".td-project").text()).toBe("全部待办");
    expect(wrapper.get(".td-path").text()).toBe("2 个项目 · 3 项");
    expect(wrapper.findAll(".td-all > .td-all-card .td-all-name").map((node) => node.text())).toEqual(["a", "b"]);
    expect(wrapper.findAll(".td-all-empty-list .td-all-name").map((node) => node.text())).toEqual(["c"]);
    expect(rowTexts(wrapper)).toEqual(["alpha one", "alpha two", "bravo one"]);
    // The aggregate uses per-project inline composers instead of a global footer or project menu.
    expect(wrapper.find(".td-footer").exists()).toBe(false);
    expect(wrapper.find(".td-menu-wrap").exists()).toBe(false);
    wrapper.unmount();
  });

  it("shows only live claims in All and clears the read-only badge when the lease expires", async () => {
    vi.useFakeTimers({ toFake: ["Date", "setInterval", "clearInterval"] });
    const leaseUntilMs = Date.now() + 30_000;
    const entries = [
      { ...todo("a1", "held"), claim: { agentKind: "codex", leaseUntilMs } },
      { ...todo("a2", "expired"), claim: { agentKind: "cursor", leaseUntilMs: Date.now() - 1 } },
    ];
    ipc.todosAllPending.mockResolvedValue([{ key: A, entries }]);
    const wrapper = await open();
    await wrapper.get(`[data-key="${ALL_KEY}"]`).trigger("click");
    await flushPromises();

    const [held, expired] = wrapper.findAll(".td-all-row");
    const badge = held.get(".todo-claim-badge");
    expect(badge.get("[data-badge]").attributes("data-badge")).toBe("codex");
    expect(badge.attributes("title")).toBe(
      i18n.global.t("todosWin.claimedTitle", {
        agent: i18n.global.t("agents.kind.codex"),
        time: absoluteTimeLabel(leaseUntilMs),
      })
    );
    expect(held.find(".td-claim-release").exists()).toBe(false);
    expect(expired.find(".todo-claim-badge").exists()).toBe(false);

    await vi.advanceTimersByTimeAsync(30_000);
    expect(held.find(".todo-claim-badge").exists()).toBe(false);
    expect(ipc.todosAllPending).toHaveBeenCalledTimes(1);
    wrapper.unmount();
  });

  it("reloads All when the todos change", async () => {
    const wrapper = await open();
    await wrapper.get(`[data-key="${ALL_KEY}"]`).trigger("click");
    await flushPromises();
    tauriEvents.listeners.get("todos-updated")?.({ payload: null });
    await flushPromises();
    expect(ipc.todosAllPending).toHaveBeenCalledTimes(2);
    wrapper.unmount();
  });

  it("completes a todo of another project from All after the undo window", async () => {
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    const wrapper = await open();
    await wrapper.get(`[data-key="${ALL_KEY}"]`).trigger("click");
    await flushPromises();
    await wrapper.findAll(".td-all-row .td-check")[2].trigger("click");
    expect(wrapper.findAll(".td-all-row")[2].classes()).toContain("completing");
    expect(ipc.todosComplete).not.toHaveBeenCalled();
    vi.advanceTimersByTime(1000);
    await flushPromises();
    expect(ipc.todosComplete).toHaveBeenCalledWith(B, "b1");
    wrapper.unmount();
  });

  it("cancels a pending complete when it is unchecked within the undo window", async () => {
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    const wrapper = await open();
    await wrapper.get(`[data-key="${ALL_KEY}"]`).trigger("click");
    await flushPromises();
    const check = wrapper.findAll(".td-all-row .td-check")[0];
    await check.trigger("click");
    await check.trigger("click");
    vi.advanceTimersByTime(2000);
    await flushPromises();
    expect(ipc.todosComplete).not.toHaveBeenCalled();
    wrapper.unmount();
  });

  it("opens a project from All with the clicked todo selected", async () => {
    const wrapper = await open();
    await wrapper.get(`[data-key="${ALL_KEY}"]`).trigger("click");
    await flushPromises();
    await wrapper.findAll(".td-all-row")[1].trigger("click");
    await flushPromises();
    expect(wrapper.get(".td-project").text()).toBe("a");
    expect(wrapper.find(".td-all").exists()).toBe(false);
    expect(wrapper.get(".td-row.selected .td-text").text()).toBe("alpha two");
    wrapper.unmount();
  });

  it("opens a project from its group header in All", async () => {
    const wrapper = await open();
    await wrapper.get(`[data-key="${ALL_KEY}"]`).trigger("click");
    await flushPromises();
    await wrapper.findAll(".td-all-open")[1].trigger("click");
    await flushPromises();
    expect(wrapper.get(".td-project").text()).toBe("b");
    expect(rowTexts(wrapper)).toEqual(["bravo one"]);
    wrapper.unmount();
  });

  it("collapses long aggregates behind a show-more button", async () => {
    ipc.todosAllPending.mockImplementation(async () => [
      {
        key: A,
        entries: Array.from({ length: 120 }, (_, i) => todo(`t${i}`, `item ${i}`)),
      },
    ]);
    const wrapper = await open();
    await wrapper.get(`[data-key="${ALL_KEY}"]`).trigger("click");
    await flushPromises();
    expect(wrapper.findAll(".td-all-row")).toHaveLength(50);
    expect(wrapper.get(".td-all-count").text()).toBe("120 项");
    expect(wrapper.get(".td-all-more").text()).toBe("显示更多（70）");
    await wrapper.get(".td-all-more").trigger("click");
    expect(wrapper.findAll(".td-all-row")).toHaveLength(100);
    await wrapper.get(".td-all-more").trigger("click");
    expect(wrapper.findAll(".td-all-row")).toHaveLength(120);
    expect(wrapper.find(".td-all-more").exists()).toBe(false);
    wrapper.unmount();
  });

  it("says so when no project has a todo", async () => {
    ipc.todosAllPending.mockImplementation(async () => []);
    const wrapper = await open();
    await wrapper.get(`[data-key="${ALL_KEY}"]`).trigger("click");
    await flushPromises();
    expect(wrapper.get(".empty-title").text()).toBe("暂无待办");
    wrapper.unmount();
  });

  it("shows the sidebar as a drawer in narrow windows and closes it on pick", async () => {
    const wrapper = await open();
    const root = wrapper.get(".todos-win");
    expect(root.classes()).not.toContain("drawer-open");
    await wrapper.get(".td-side-toggle").trigger("click");
    expect(root.classes()).toContain("drawer-open");
    expect(wrapper.find(".td-scrim").exists()).toBe(true);
    await wrapper.get(".td-scrim").trigger("click");
    expect(root.classes()).not.toContain("drawer-open");
    await wrapper.get(".td-side-toggle").trigger("click");
    await wrapper.get(`[data-key="${B}"]`).trigger("click");
    await flushPromises();
    expect(root.classes()).not.toContain("drawer-open");
    wrapper.unmount();
  });

  it("jumps to the project search on the find shortcut", async () => {
    const wrapper = await open();
    window.dispatchEvent(
      // jsdom is never a Mac, so the primary modifier is Ctrl.
      new KeyboardEvent("keydown", { key: "f", ctrlKey: true, cancelable: true })
    );
    await flushPromises();
    expect(document.activeElement).toBe(wrapper.get(".td-side-input").element);
    wrapper.unmount();
  });

  it("shows and copies the Windows drive path while keeping the original todo project key", async () => {
    const path = "F:\\工作区\\my app";
    const key = "\\\\?\\" + path;
    const projects = [{ key, name: "my app", count: 1, history: 0, section: "withTodos" }];
    ipc.todosProjects.mockResolvedValue(projects);
    ipc.todosProjectsEnriched.mockResolvedValue(projects);
    const writeText = vi.fn();
    Object.defineProperty(navigator, "clipboard", { value: { writeText }, configurable: true });
    const wrapper = await open(key);
    expect(ipc.todosList).toHaveBeenCalledWith(key);
    expect(wrapper.get(".td-path").text()).toBe(path);
    expect(wrapper.get(".td-path").attributes("title")).toBe(path);
    await wrapper.get(".td-menu-wrap .td-icon-btn").trigger("click");
    await wrapper.findAll(".td-menu-item")[0].trigger("click");
    expect(writeText).toHaveBeenCalledWith(path);
    wrapper.unmount();
  });

  it("copies the project path and reveals the folder from the project menu", async () => {
    const writeText = vi.fn(async (_text: string) => {});
    Object.defineProperty(navigator, "clipboard", { value: { writeText }, configurable: true });
    const wrapper = await open();
    expect(wrapper.find(".td-menu").exists()).toBe(false);
    await wrapper.get(".td-menu-wrap .td-icon-btn").trigger("click");
    const items = wrapper.findAll(".td-menu-item");
    expect(items).toHaveLength(2);
    await items[0].trigger("click");
    await flushPromises();
    expect(writeText).toHaveBeenCalledWith(A);
    expect(wrapper.find(".td-menu").exists()).toBe(false);

    await wrapper.get(".td-menu-wrap .td-icon-btn").trigger("click");
    await wrapper.findAll(".td-menu-item")[1].trigger("click");
    await flushPromises();
    expect(ipc.openPath).toHaveBeenCalledWith(A);
    wrapper.unmount();
  });
});


// ===== iCloud sync line and the global clear-history confirmation (spec todo-sync §9.6, §9.7, T16) =====

function syncStatus(patch: Record<string, unknown> = {}): Record<string, unknown> {
  const now = Date.now();
  return {
    supported: true,
    enabled: true,
    syncing: false,
    deviceName: "Studio",
    paused: null,
    lastPullOkMs: now - 40_000,
    lastPushOkMs: now - 100_000,
    unsynced: 0,
    todos: 3,
    history: 2,
    devices: [],
    helper: { state: "running", version: "1", environment: "production", problem: null, installed: true },
    lastTick: null,
    newerState: false,
    ...patch,
  };
}

// TodosView starts sync on the second frame after rendering local data.
async function finishFirstPaint() {
  vi.advanceTimersToNextFrame();
  vi.advanceTimersToNextFrame();
  await flushPromises();
}

async function openSyncedView(project: string = A) {
  window.history.replaceState(null, "", "?" + new URLSearchParams({ project }));
  const wrapper = mount(TodosView, { attachTo: document.body, global: { plugins: [i18n] } });
  await flushPromises();
  await finishFirstPaint();
  return wrapper;
}

describe("TodosView iCloud sync", () => {
  beforeEach(() => {
    vi.useFakeTimers({ toFake: ["requestAnimationFrame", "cancelAnimationFrame"] });
    vi.clearAllMocks();
    tauriEvents.listeners.clear();
    i18n.global.locale.value = "zh";
    Element.prototype.scrollIntoView = vi.fn();
    useWorkspace();
    ipc.todosHistory.mockImplementation(async () => [
      { id: "h1", text: "done one", createdAtMs: 1, agentKind: null, doneAtMs: 2 },
      { id: "h2", text: "done two", createdAtMs: 1, agentKind: null, doneAtMs: 3 },
    ]);
  });

  afterEach(() => {
    vi.useRealTimers();
    window.history.replaceState(null, "", "/");
    document.body.innerHTML = "";
  });

  it("shows no sync line where iCloud sync does not exist", async () => {
    const wrapper = await openSyncedView();
    expect(ipc.todoSyncStatus).toHaveBeenCalledTimes(1);
    expect(wrapper.find('[data-testid="sync-footer"]').exists()).toBe(false);
    expect(wrapper.find(".td-side-foot").exists()).toBe(false);
    wrapper.unmount();
  });

  it("offers iCloud sync while the todos are local only, and opens its card in Settings", async () => {
    ipc.todoSyncStatus.mockResolvedValue(syncStatus({ enabled: false }));
    const wrapper = await openSyncedView();
    const footer = wrapper.get('[data-testid="sync-footer"]');
    expect(footer.text()).toContain("仅本机");
    await footer.get(".td-sync-action").trigger("click");
    expect(ipc.openSettings).toHaveBeenCalledWith("labs#todo-sync-card");
    wrapper.unmount();
  });

  it("says how long ago it synced, and nothing about it before the first frame", async () => {
    ipc.todoSyncStatus.mockResolvedValue(syncStatus());
    window.history.replaceState(null, "", "?" + new URLSearchParams({ project: A }));
    const wrapper = mount(TodosView, { attachTo: document.body, global: { plugins: [i18n] } });
    await flushPromises();
    // The data is on screen; the status has not been asked for yet (it waits for the first frame).
    expect(ipc.todosList).toHaveBeenCalled();
    expect(wrapper.find('[data-testid="sync-footer"]').exists()).toBe(false);
    await finishFirstPaint();
    expect(wrapper.get('[data-testid="sync-footer"]').text()).toContain("已同步 · 40 秒前");
    wrapper.unmount();
  });

  it("retries a full iCloud from the line itself", async () => {
    ipc.todoSyncStatus.mockResolvedValue(syncStatus({ paused: "quota" }));
    const wrapper = await openSyncedView();
    const footer = wrapper.get('[data-testid="sync-footer"]');
    expect(footer.text()).toContain("iCloud 空间不足");
    await footer.get(".td-sync-action").trigger("click");
    await flushPromises();
    expect(ipc.todoSyncResume).toHaveBeenCalledTimes(1);
    expect(ipc.openSettings).not.toHaveBeenCalled();
    wrapper.unmount();
  });

  async function openHistoryDialog(wrapper: Awaited<ReturnType<typeof openSyncedView>>) {
    await wrapper.get(".td-hist-toggle").trigger("click");
    await wrapper.get(".td-hist-head .td-clear").trigger("click");
    await flushPromises();
  }

  it("says clearing the history clears it on every Mac, with the cloud's count", async () => {
    ipc.todoSyncStatus.mockResolvedValue(syncStatus());
    ipc.todoSyncHistoryCount.mockResolvedValue(14);
    const wrapper = await openSyncedView();
    await openHistoryDialog(wrapper);
    expect(ipc.todoSyncHistoryCount).toHaveBeenCalledWith(A);
    const dialog = wrapper.get(".td-dialog");
    expect(dialog.text()).toContain("所有 Mac 与 iCloud");
    expect(dialog.text()).toContain("共 14 条");
    await dialog.get(".td-btn-danger").trigger("click");
    await flushPromises();
    expect(ipc.todosHistoryClear).toHaveBeenCalledWith(A);
    wrapper.unmount();
  });

  it("keeps the local wording for a project that does not sync, or while sync is off", async () => {
    ipc.todoSyncStatus.mockResolvedValue(syncStatus());
    ipc.todoSyncHistoryCount.mockResolvedValue(null);
    let wrapper = await openSyncedView();
    await openHistoryDialog(wrapper);
    expect(wrapper.get(".td-dialog").text()).toContain("将删除本项目的 2 条历史记录");
    wrapper.unmount();

    ipc.todoSyncStatus.mockResolvedValue(syncStatus({ enabled: false }));
    ipc.todoSyncHistoryCount.mockClear();
    wrapper = await openSyncedView();
    await openHistoryDialog(wrapper);
    expect(ipc.todoSyncHistoryCount).not.toHaveBeenCalled();
    expect(wrapper.get(".td-dialog").text()).toContain("将删除本项目的 2 条历史记录");
    wrapper.unmount();
  });

  it("warns that clearing the todos of a synced project deletes them on the other Macs too", async () => {
    ipc.todoSyncStatus.mockResolvedValue(syncStatus());
    ipc.todoSyncHistoryCount.mockResolvedValue(5);
    const wrapper = await openSyncedView();
    await wrapper.get(".td-clear-row .td-clear").trigger("click");
    await flushPromises();
    expect(wrapper.get(".td-dialog").text()).toContain("也会从其他 Mac 上删除");
    wrapper.unmount();
  });
});


// ===== iCloud mode: merged projects, projects without a directory here, origins (spec todo-sync §9.2–§9.6) =====

describe("TodosView iCloud projects", () => {
  const APP = "github.com/acme/app";
  const APP_WT = "/Users/me/app-wt";
  const APP_DIR = "/Users/me/app";
  const DOTS_KEY = "icloud:github.com/acme/dotfiles";
  const NOTES = "/Users/me/Scratch/notes";

  const projects = [
    { key: APP_WT, name: "app-wt", count: 2, history: 2, section: "withTodos" },
    { key: APP_DIR, name: "app", count: 2, history: 2, section: "withTodos" },
    { key: DOTS_KEY, name: "dotfiles", count: 1, history: 0, section: "withTodos" },
    { key: NOTES, name: "notes", count: 1, history: 0, section: "withTodos" },
    { key: "/Users/me/blog", name: "blog", count: 0, history: 0, section: "recent" },
  ];
  const sync = [
    {
      identity: APP,
      keys: [APP_DIR, APP_WT],
      cloudKey: null,
      macs: [
        { name: "Studio", lastSyncMs: Date.now() - 60_000, thisMac: true },
        { name: "Air", lastSyncMs: Date.now() - 3_600_000, thisMac: false },
      ],
    },
    {
      identity: "github.com/acme/dotfiles",
      keys: [],
      cloudKey: DOTS_KEY,
      macs: [{ name: "Air", lastSyncMs: 1, thisMac: false }],
    },
    { identity: "github.com/acme/blog", keys: ["/Users/me/blog"], cloudKey: null, macs: [] },
  ];

  beforeEach(() => {
    vi.useFakeTimers({ toFake: ["requestAnimationFrame", "cancelAnimationFrame"] });
    vi.clearAllMocks();
    tauriEvents.listeners.clear();
    i18n.global.locale.value = "zh";
    Element.prototype.scrollIntoView = vi.fn();
    window.history.replaceState(null, "", "?" + new URLSearchParams({ project: APP_WT }));
    ipc.todosProjects.mockImplementation(async () => projects);
    ipc.todosProjectsEnriched.mockImplementation(async () => projects);
    ipc.todoSyncProjects.mockImplementation(async () => sync);
    ipc.todosInit.mockImplementation(async () => ({
      theme: "system",
      lang: "zh",
      popupSubmitKey: "cmdEnter",
      newTaskSupported: true,
      home: "/Users/me",
    }));
    ipc.todosList.mockImplementation(async (project?: string) =>
      project === DOTS_KEY
        ? [todo("d1", "zsh startup time")]
        : project === APP_WT || project === APP_DIR
          ? [todo("a1", "alpha one"), todo("a2", "alpha two")]
          : []
    );
    ipc.todosAllPending.mockImplementation(async () => [
      { key: APP_WT, entries: [todo("a1", "alpha one"), todo("a2", "alpha two")] },
      { key: APP_DIR, entries: [todo("a1", "alpha one"), todo("a2", "alpha two")] },
      { key: DOTS_KEY, entries: [todo("d1", "zsh startup time")] },
      { key: NOTES, entries: [todo("n1", "reading notes")] },
    ]);
    ipc.todoSyncStatus.mockResolvedValue(syncStatus());
  });

  afterEach(() => {
    vi.useRealTimers();
    window.history.replaceState(null, "", "/");
    document.body.innerHTML = "";
  });

  it("groups the sidebar by repository from the very first paint", async () => {
    const wrapper = mount(TodosView, { attachTo: document.body, global: { plugins: [i18n] } });
    await flushPromises();
    // No status yet (it waits for the first frame), and still the iCloud layout.
    expect(ipc.todoSyncStatus).not.toHaveBeenCalled();
    expect(wrapper.findAll(".td-side-section-title").map((t) => t.text())).toEqual([
      "iCloud 同步的项目",
      "仅本机（不同步）",
    ]);
    const keys = wrapper.findAll("[role=option]").map((o) => o.attributes("data-key"));
    expect(keys).toEqual([ALL_KEY, APP_WT, DOTS_KEY, NOTES]);
    expect(wrapper.get(".td-side-fold").text()).toContain("暂无待办的项目（1）");
    // The first project is selected by the row's key; the header speaks of the repository.
    expect(wrapper.get(".td-project").text()).toBe("app");
    expect(wrapper.get(".td-path").text()).toBe(APP);
    wrapper.unmount();
  });

  it("tags the header with this Mac's directories and the Macs, with hover lists", async () => {
    const wrapper = await openSyncedView(APP_WT);
    const tags = wrapper.findAll(".td-path-row .td-tag");
    expect(tags.map((t) => t.text())).toEqual(["本机 2 个目录", "2 台 Mac"]);
    expect(tags[0].attributes("title")).toBe("~/app\n~/app-wt");
    expect(tags[1].attributes("title")).toContain("Studio · 本机 · ");
    expect(tags[1].attributes("title")).toContain("Air · ");
    wrapper.unmount();
  });

  it("opens a project that has no directory here, and says so", async () => {
    const wrapper = await openSyncedView(APP_WT);
    await wrapper.get(`[data-key="${DOTS_KEY}"]`).trigger("click");
    await flushPromises();
    expect(ipc.todosList).toHaveBeenLastCalledWith(DOTS_KEY);
    expect(wrapper.get(".td-project").text()).toBe("dotfiles");
    expect(wrapper.get(".td-path").text()).toBe("github.com/acme/dotfiles");
    expect(wrapper.get(".td-tag-cloud").text()).toBe("仅云端");
    expect(wrapper.get(".td-note").text()).toContain("这台 Mac 上没有 dotfiles 的目录");
    // No folder, so no new task from it.
    expect(wrapper.find(".td-newtask").exists()).toBe(false);
    wrapper.unmount();
  });

  it("adds to a project without a directory like to any other", async () => {
    const wrapper = await openSyncedView(APP_WT);
    await wrapper.get(`[data-key="${DOTS_KEY}"]`).trigger("click");
    await flushPromises();
    await wrapper.get(".td-input").setValue("another idea");
    await wrapper.get(".td-btn-add").trigger("click");
    await flushPromises();
    expect(ipc.todosAdd).toHaveBeenCalledWith(DOTS_KEY, "another idea", [], []);
    wrapper.unmount();
  });

  it("offers the repository address, no folder and removal in the menu of such a project", async () => {
    const writeText = vi.fn(async (_text: string) => {});
    Object.defineProperty(navigator, "clipboard", { value: { writeText }, configurable: true });
    const wrapper = await openSyncedView(APP_WT);
    await wrapper.get(`[data-key="${DOTS_KEY}"]`).trigger("click");
    await flushPromises();
    await wrapper.get(".td-menu-wrap .td-icon-btn").trigger("click");
    const items = wrapper.findAll(".td-menu-item");
    expect(items.map((i) => i.text().replace(/^在(访达|资源管理器|文件管理器)中显示/, "在X中显示"))).toEqual([
      "复制仓库地址",
      "在X中显示（本机没有该仓库）",
      "从 iCloud 移除此项目…",
    ]);
    expect(items[1].attributes("disabled")).toBeDefined();
    await items[0].trigger("click");
    expect(writeText).toHaveBeenCalledWith("github.com/acme/dotfiles");
    wrapper.unmount();
  });

  it("keeps the folder items for a project that has directories", async () => {
    const wrapper = await openSyncedView(APP_WT);
    await wrapper.get(".td-menu-wrap .td-icon-btn").trigger("click");
    expect(
      wrapper.findAll(".td-menu-item").map((i) => i.text().replace(/^在(访达|资源管理器|文件管理器)中显示$/, "在X中显示"))
    ).toEqual(["复制仓库地址", "复制路径", "在X中显示", "从 iCloud 移除此项目…"]);
    expect(wrapper.findAll(".td-menu-item")[2].attributes("disabled")).toBeUndefined();
    wrapper.unmount();
  });

  it("asks before removing a project from iCloud, naming everything it deletes", async () => {
    ipc.todoSyncHistoryCount.mockResolvedValue(9);
    const wrapper = await openSyncedView(APP_WT);
    await wrapper.get(`[data-key="${DOTS_KEY}"]`).trigger("click");
    await flushPromises();
    await wrapper.get(".td-menu-wrap .td-icon-btn").trigger("click");
    await wrapper.findAll(".td-menu-item")[2].trigger("click");
    await flushPromises();
    const dialog = wrapper.get(".td-dialog");
    expect(dialog.get("h3").text()).toBe("从 iCloud 移除「dotfiles」？");
    expect(dialog.text()).toContain("全部待办（1 项）和执行历史（9 条）");
    expect(dialog.text()).toContain("所有 Mac 与 iCloud");
    expect(ipc.todoSyncRemoveProject).not.toHaveBeenCalled();

    await dialog.get(".td-btn-danger").trigger("click");
    await flushPromises();
    expect(ipc.todoSyncRemoveProject).toHaveBeenCalledWith(DOTS_KEY);
    // Nothing is left to show for it: the window lands on the aggregate.
    expect(wrapper.get(".td-project").text()).toBe("全部待办");
    wrapper.unmount();
  });

  it("shows where todos came from, which Mac finished them and attachments that are elsewhere", async () => {
    ipc.todoSyncProjectDetails.mockResolvedValue({
      createdOn: { a2: "Air" },
      doneOn: { h1: { device: "Air", thisMac: false }, h2: { device: "Studio", thisMac: true } },
      attachments: { a1: { count: 2, device: "Air" } },
    });
    ipc.todosHistory.mockImplementation(async () => [
      { id: "h1", text: "done one", createdAtMs: 1, agentKind: null, doneAtMs: 2 },
      { id: "h2", text: "done two", createdAtMs: 1, agentKind: null, doneAtMs: 3 },
    ]);
    const wrapper = await openSyncedView(APP_WT);
    const rows = wrapper.findAll(".td-list > .td-row");
    expect(rows[0].find(".td-origin").exists()).toBe(false);
    expect(rows[0].get(".td-att-hint").text()).toBe("2 个附件 · 在 Air 上");
    expect(rows[1].get(".td-origin").text()).toContain("Air");
    expect(rows[1].find(".td-att-hint").exists()).toBe(false);

    await wrapper.get(".td-hist-toggle").trigger("click");
    expect(wrapper.get(".td-hist-shared").text()).toBe("所有 Mac 共享");
    const origins = wrapper.findAll(".td-hist-row .td-origin").map((o) => o.text().replace(/[·\s]+/g, " ").trim());
    expect(origins).toEqual(["Air", "本机"]);
    wrapper.unmount();
  });

  it("marks cloud-only and local-only groups in All todos", async () => {
    const wrapper = await openSyncedView(APP_WT);
    await wrapper.get(`[data-key="${ALL_KEY}"]`).trigger("click");
    await flushPromises();
    const heads = wrapper.findAll(".td-all > .td-all-card .td-all-head");
    expect(heads.map((h) => h.get(".td-all-name").text())).toEqual(["app", "dotfiles", "notes"]);
    expect(heads[1].get(".td-tag-cloud").text()).toBe("仅云端 · 本机没有该仓库");
    expect(heads[1].get(".td-all-open").text()).toBe("查看 ›");
    expect(heads[2].get(".td-tag").text()).toBe("仅本机");
    expect(heads[2].get(".td-all-open").text()).toBe("打开项目 ›");
    expect(wrapper.findAll(".td-all-empty-list .td-all-name").map((n) => n.text())).toEqual(["blog"]);
    expect(wrapper.get(".td-path").text()).toContain("含 1 个仅本机项目");
    wrapper.unmount();
  });

  it("unfolds the section of an empty project when it is the selection", async () => {
    const wrapper = mount(TodosView, {
      attachTo: document.body,
      global: { plugins: [i18n] },
    });
    await flushPromises();
    await wrapper.get(".td-side-fold").trigger("click");
    expect(wrapper.find('[data-key="/Users/me/blog"]').exists()).toBe(true);
    await wrapper.get('[data-key="/Users/me/blog"]').trigger("click");
    await flushPromises();
    // Folding it while it holds the selection is the user's call and sticks.
    await wrapper.get(".td-side-fold").trigger("click");
    expect(wrapper.find('[data-key="/Users/me/blog"]').exists()).toBe(false);
    wrapper.unmount();
  });

  it("keeps the local layout while nothing is synced", async () => {
    ipc.todoSyncProjects.mockImplementation(async () => []);
    const wrapper = await openSyncedView(APP_WT);
    expect(wrapper.findAll(".td-side-section-title").map((t) => t.text())).toEqual([
      "待办项目",
      "最近项目",
    ]);
    expect(wrapper.find(".td-path-row .td-tag").exists()).toBe(false);
    expect(wrapper.find(".td-side-fold").exists()).toBe(false);
    wrapper.unmount();
  });
});

describe("TodosView claims and reminders", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    tauriEvents.listeners.clear();
    i18n.global.locale.value = "zh";
    Element.prototype.scrollIntoView = vi.fn();
  });

  afterEach(() => {
    window.history.replaceState(null, "", "/");
    document.body.innerHTML = "";
  });

  async function openWith(entries: unknown[], history: unknown[] = []) {
    window.history.replaceState(null, "", "?" + new URLSearchParams({ project: "/project" }));
    const project = [
      { key: "/project", name: "project", count: entries.length, history: history.length, section: "withTodos" },
    ];
    ipc.todosProjects.mockResolvedValue(project);
    ipc.todosProjectsEnriched.mockResolvedValue(project);
    ipc.todosList.mockResolvedValue(entries);
    ipc.todosHistory.mockResolvedValue(history);
    const wrapper = mount(TodosView, { attachTo: document.body, global: { plugins: [i18n] } });
    await flushPromises();
    return wrapper;
  }

  const queueRows = (wrapper: Awaited<ReturnType<typeof openWith>>) =>
    wrapper.findAll(".td-row:not(.td-hist-row)");

  it("labels a todo an Agent holds and lets the person release it", async () => {
    const wrapper = await openWith([
      {
        id: "t1",
        text: "held",
        createdAtMs: 1,
        claim: { agentKind: "cursor", leaseUntilMs: Date.now() + 60_000 },
      },
      { id: "t2", text: "free", createdAtMs: 1 },
    ]);
    const rows = queueRows(wrapper);
    const agent = i18n.global.t("agents.kind.cursor");
    const badge = rows[0].get(".td-claim");
    expect(badge.text()).toBe("进行中");
    expect(badge.get("[data-badge]").attributes("data-badge")).toBe("cursor");
    expect(badge.attributes("aria-label")).toBe(`进行中 · ${agent}`);
    expect(badge.attributes("title")).toContain(agent);
    expect(rows[1].find(".td-claim").exists()).toBe(false);
    expect(rows[1].find(".td-claim-release").exists()).toBe(false);
    await rows[0].get(".td-claim-release").trigger("click");
    await flushPromises();
    expect(ipc.todosReleaseClaim).toHaveBeenCalledWith("/project", "t1");
    wrapper.unmount();
  });

  it("does not show a claim whose lease has run out", async () => {
    const wrapper = await openWith([
      {
        id: "t1",
        text: "lapsed",
        createdAtMs: 1,
        claim: { agentKind: "cursor", leaseUntilMs: Date.now() - 1 },
      },
    ]);
    expect(wrapper.find(".td-claim").exists()).toBe(false);
    expect(wrapper.find(".td-claim-release").exists()).toBe(false);
    wrapper.unmount();
  });

  it("switches a todo to reminder only and back", async () => {
    const wrapper = await openWith([
      { id: "t1", text: "call her", createdAtMs: 1 },
      { id: "t2", text: "note to self", createdAtMs: 1, reminderOnly: true },
    ]);
    const rows = queueRows(wrapper);
    expect(rows[0].find(".td-reminder-tag").exists()).toBe(false);
    await rows[0].get(".td-remind-btn").trigger("click");
    await flushPromises();
    expect(ipc.todosSetReminderOnly).toHaveBeenCalledWith("/project", "t1", true);

    expect(rows[1].get(".td-reminder-tag").text()).toBe("仅提醒我");
    expect(rows[1].find(".td-remind-btn").exists()).toBe(false);
    await rows[1].get(".td-reminder-tag").trigger("click");
    await flushPromises();
    expect(ipc.todosSetReminderOnly).toHaveBeenCalledWith("/project", "t2", false);
    wrapper.unmount();
  });

  it("names the Agent that completed a todo, and a todo that was started as a task", async () => {
    const wrapper = await openWith(
      [],
      [
        { id: "h1", text: "by agent", createdAtMs: 1, doneAtMs: 3, doneBy: "claude", doneHow: "agent" },
        { id: "h2", text: "started", createdAtMs: 1, doneAtMs: 2, doneHow: "dispatched" },
        { id: "h3", text: "ticked", createdAtMs: 1, doneAtMs: 1, doneHow: "checked" },
      ]
    );
    await wrapper.get(".td-hist-toggle").trigger("click");
    const rows = wrapper.findAll(".td-hist-row");
    const agent = i18n.global.t("agents.kind.claude");
    expect(rows[0].text()).toContain(`${agent} 完成`);
    expect(rows[1].text()).toContain("已派发执行");
    expect(rows[2].text()).not.toContain("完成");
    expect(rows[2].text()).not.toContain("已派发执行");
    wrapper.unmount();
  });
});

describe("TodosView threads", () => {
  const agent = { kind: "agent", agentKind: "cursor" } as const;

  const note = (id: string, text: string) => ({
    kind: "note",
    id,
    atMs: 1_000,
    by: agent,
    text,
    files: [],
  });

  const question = (id: string, text: string) => ({
    kind: "question",
    id,
    atMs: 2_000,
    by: agent,
    question: text,
    options: [
      { text: "Yes", recommended: true },
      { text: "No", recommended: false },
    ],
    answer: null,
  });

  /** A todo whose thread ends in a question nobody answered. */
  const waiting = (id: string, text: string, questionText: string) => ({
    id,
    text,
    createdAtMs: 1,
    thread: [note(`${id}-n`, "looking into it"), question(`${id}-q`, questionText)],
    waiting: { itemId: `${id}-q`, askedAtMs: 2_000, question: questionText, open: 1 },
  });

  beforeEach(() => {
    vi.clearAllMocks();
    tauriEvents.listeners.clear();
    i18n.global.locale.value = "zh";
    Element.prototype.scrollIntoView = vi.fn();
  });

  afterEach(() => {
    window.history.replaceState(null, "", "/");
    document.body.innerHTML = "";
  });

  async function openWith(entries: unknown[]) {
    window.history.replaceState(null, "", "?" + new URLSearchParams({ project: "/project" }));
    const project = [
      { key: "/project", name: "project", count: entries.length, history: 0, section: "withTodos" },
    ];
    ipc.todosProjects.mockResolvedValue(project);
    ipc.todosProjectsEnriched.mockResolvedValue(project);
    ipc.todosList.mockResolvedValue(entries);
    ipc.todosHistory.mockResolvedValue([]);
    const wrapper = mount(TodosView, { attachTo: document.body, global: { plugins: [i18n] } });
    await flushPromises();
    return wrapper;
  }

  const queueRows = (wrapper: Awaited<ReturnType<typeof openWith>>) =>
    wrapper.findAll(".td-row:not(.td-hist-row)");

  it("marks a todo that waits for the person and opens its thread from the row", async () => {
    const wrapper = await openWith([
      waiting("t1", "pick a name", "Rename it?"),
      { id: "t2", text: "free", createdAtMs: 1 },
    ]);
    const rows = queueRows(wrapper);
    expect(rows[0].get(".td-waiting-line").text()).toContain("等你回复");
    expect(rows[0].get(".td-waiting-line").text()).toContain("Rename it?");
    expect(rows[1].find(".td-waiting-line").exists()).toBe(false);
    expect(wrapper.get(".td-waiting-jump").text()).toBe("1 条等你回复");
    expect(wrapper.find(".td-detail").exists()).toBe(false);

    await rows[0].get(".td-waiting-line").trigger("click");
    const panel = wrapper.get(".td-detail");
    expect(panel.get(".td-detail-todo").text()).toBe("pick a name");
    expect(panel.findAll(".td-item")).toHaveLength(2);
    expect(rows[0].get(".td-thread-chip").attributes("aria-pressed")).toBe("true");

    await panel.get(".td-detail-close").trigger("click");
    expect(wrapper.find(".td-detail").exists()).toBe(false);
    wrapper.unmount();
  });

  it("counts a thread on the row and opens or closes it with the chip", async () => {
    const wrapper = await openWith([
      {
        id: "t1",
        text: "with notes",
        createdAtMs: 1,
        thread: [note("a", "one"), note("b", "two")],
      },
      { id: "t2", text: "without", createdAtMs: 1 },
    ]);
    const rows = queueRows(wrapper);
    expect(rows[0].get(".td-thread-count").text()).toBe("2");
    expect(rows[1].find(".td-thread-count").exists()).toBe(false);
    expect(wrapper.find(".td-waiting-jump").exists()).toBe(false);

    await rows[0].get(".td-thread-chip").trigger("click");
    expect(wrapper.findAll(".td-item").map((node) => node.attributes("data-item-id"))).toEqual(["a", "b"]);
    // Another todo's chip switches the panel over to that todo.
    await rows[1].get(".td-thread-chip").trigger("click");
    expect(wrapper.get(".td-detail-todo").text()).toBe("without");
    expect(wrapper.find(".td-thread-empty").exists()).toBe(true);
    await rows[1].get(".td-thread-chip").trigger("click");
    expect(wrapper.find(".td-detail").exists()).toBe(false);
    wrapper.unmount();
  });

  it("jumps from one waiting todo to the next, wrapping around", async () => {
    const wrapper = await openWith([
      waiting("t1", "first", "Q1?"),
      { id: "t2", text: "plain", createdAtMs: 1 },
      waiting("t3", "third", "Q3?"),
    ]);
    const jump = wrapper.get(".td-waiting-jump");
    expect(jump.text()).toBe("2 条等你回复");
    await jump.trigger("click");
    expect(wrapper.get(".td-detail-todo").text()).toBe("first");
    await jump.trigger("click");
    expect(wrapper.get(".td-detail-todo").text()).toBe("third");
    await jump.trigger("click");
    expect(wrapper.get(".td-detail-todo").text()).toBe("first");
    wrapper.unmount();
  });

  it("writes a note from the panel with the backend's size limit, then reloads", async () => {
    ipc.todosInit.mockResolvedValueOnce({
      theme: "system",
      lang: "zh",
      popupSubmitKey: "cmdEnter",
      newTaskSupported: false,
      threadTextMax: 123,
    });
    const wrapper = await openWith([{ id: "t1", text: "talk", createdAtMs: 1 }]);
    await queueRows(wrapper)[0].get(".td-thread-chip").trigger("click");
    const box = wrapper.get(".td-composer-input");
    expect(box.attributes("maxlength")).toBe("123");
    await box.setValue("hi there");
    const lists = ipc.todosList.mock.calls.length;
    await wrapper.get(".td-composer-send").trigger("click");
    await flushPromises();
    expect(ipc.todosNote).toHaveBeenCalledWith("/project", "t1", "hi there", []);
    expect(ipc.todosList.mock.calls.length).toBeGreaterThan(lists);
    wrapper.unmount();
  });

  it("answers a question from the panel", async () => {
    const wrapper = await openWith([waiting("t1", "pick a name", "Rename it?")]);
    await queueRows(wrapper)[0].get(".td-waiting-line").trigger("click");
    await wrapper.get(".td-option-pick").trigger("click");
    await wrapper.get(".td-answer-send").trigger("click");
    await flushPromises();
    expect(ipc.todosAnswer).toHaveBeenCalledWith("/project", "t1", "t1-q", ["Yes"], null);
    wrapper.unmount();
  });

  it("closes the panel when its todo leaves the queue", async () => {
    const wrapper = await openWith([waiting("t1", "pick a name", "Rename it?")]);
    await queueRows(wrapper)[0].get(".td-waiting-line").trigger("click");
    expect(wrapper.find(".td-detail").exists()).toBe(true);
    ipc.todosList.mockResolvedValue([]);
    tauriEvents.listeners.get("todos-updated")?.({ payload: null });
    await flushPromises();
    expect(wrapper.find(".td-detail").exists()).toBe(false);
    wrapper.unmount();
  });

  it("keeps the panel open while the thread changes underneath it", async () => {
    const wrapper = await openWith([waiting("t1", "pick a name", "Rename it?")]);
    await queueRows(wrapper)[0].get(".td-waiting-line").trigger("click");
    expect(wrapper.findAll(".td-item")).toHaveLength(2);
    // An Agent adds a note: the panel shows it without being reopened.
    ipc.todosList.mockResolvedValue([
      {
        ...waiting("t1", "pick a name", "Rename it?"),
        thread: [note("t1-n", "looking into it"), note("t1-m", "one more thing"), question("t1-q", "Rename it?")],
      },
    ]);
    tauriEvents.listeners.get("todos-updated")?.({ payload: null });
    await flushPromises();
    expect(wrapper.findAll(".td-item")).toHaveLength(3);
    wrapper.unmount();
  });

  it("closes the panel when another project is opened", async () => {
    const wrapper = await openWith([waiting("t1", "pick a name", "Rename it?")]);
    const both = [
      { key: "/project", name: "project", count: 1, history: 0, section: "withTodos" },
      { key: "/other", name: "other", count: 0, history: 0, section: "recent" },
    ];
    ipc.todosProjects.mockResolvedValue(both);
    ipc.todosProjectsEnriched.mockResolvedValue(both);
    await queueRows(wrapper)[0].get(".td-waiting-line").trigger("click");
    expect(wrapper.find(".td-detail").exists()).toBe(true);
    ipc.todosList.mockResolvedValue([]);
    tauriEvents.listeners.get("todos-goto-project")?.({ payload: "/other" });
    await flushPromises();
    expect(wrapper.find(".td-detail").exists()).toBe(false);
    wrapper.unmount();
  });

  it("offers the waiting mark in All and opens the thread in its project", async () => {
    const entries = [waiting("t1", "pick a name", "Rename it?"), { id: "t2", text: "free", createdAtMs: 1 }];
    const wrapper = await openWith(entries);
    ipc.todosAllPending.mockResolvedValue([{ key: "/project", entries }]);
    await wrapper.get(`[data-key="${ALL_KEY}"]`).trigger("click");
    await flushPromises();
    const tags = wrapper.findAll(".td-all-row .td-waiting-tag");
    expect(tags).toHaveLength(1);
    await tags[0].trigger("click");
    await flushPromises();
    expect(wrapper.find(".td-all").exists()).toBe(false);
    expect(wrapper.get(".td-detail-todo").text()).toBe("pick a name");
    wrapper.unmount();
  });

  it("leaves an image paste inside the panel to the panel", async () => {
    const wrapper = await openWith([{ id: "t1", text: "talk", createdAtMs: 1 }]);
    await queueRows(wrapper)[0].get(".td-thread-chip").trigger("click");
    const image = new File(["x"], "x.png", { type: "image/png" });
    const items = [{ kind: "file", type: "image/png", getAsFile: () => image }] as unknown as DataTransferItemList;
    wrapper.get(".td-composer-input").element.dispatchEvent(pasteEvent(items));
    await flushPromises();
    expect(ipc.todosAttachPastedImages).not.toHaveBeenCalled();
    wrapper.unmount();
  });
});

// ===== Neutral fresh open & All-todos inline per-project add (D151) =====

describe("TodosView neutral open and All todos inline add", () => {
  const LEGACY_MEMORY_KEY = "askhuman.todos.view";
  let url = "";

  beforeEach(() => {
    vi.clearAllMocks();
    tauriEvents.listeners.clear();
    tauriEvents.dragDrop = null;
    localStorage.clear();
    i18n.global.locale.value = "zh";
    Element.prototype.scrollIntoView = vi.fn();
    useWorkspace();
    url = window.location.href;
  });
  afterEach(() => {
    window.history.replaceState(null, "", url);
    document.body.innerHTML = "";
  });

  async function openAt(params: Record<string, string> = {}) {
    const query = new URLSearchParams(params).toString();
    window.history.replaceState(null, "", query ? `?${query}` : "/");
    const wrapper = mount(TodosView, { attachTo: document.body, global: { plugins: [i18n] } });
    await flushPromises();
    return wrapper;
  }

  const selectedKeys = (wrapper: Awaited<ReturnType<typeof openAt>>) =>
    wrapper
      .findAll("[role=option]")
      .filter((node) => node.attributes("aria-selected") === "true")
      .map((node) => node.attributes("data-key"));

  it("opens neutrally on All todos, ignores legacy localStorage memory, and never writes it", async () => {
    localStorage.setItem(LEGACY_MEMORY_KEY, JSON.stringify({ all: false, project: B }));

    const neutral = await openAt();
    expect(selectedKeys(neutral)).toEqual([ALL_KEY]);
    expect(neutral.get(".td-project").text()).toBe("全部待办");
    await neutral.get(`[data-key="${B}"]`).trigger("click");
    await flushPromises();
    neutral.unmount();

    // Closing after viewing project B and reopening neutrally (or with legacy keep=1) starts fresh on All todos.
    const reopened = await openAt({ keep: "1" });
    expect(selectedKeys(reopened)).toEqual([ALL_KEY]);
    expect(reopened.get(".td-project").text()).toBe("全部待办");
    // Legacy memory was never updated.
    expect(JSON.parse(localStorage.getItem(LEGACY_MEMORY_KEY) ?? "null")).toEqual({ all: false, project: B });
    reopened.unmount();
  });

  it("still opens an explicit project URL directly", async () => {
    const explicit = await openAt({ project: C });
    expect(selectedKeys(explicit)).toEqual([C]);
    expect(explicit.get(".td-project").text()).toBe("c");
    explicit.unmount();
  });

  it("shows default-expanded empty projects with inline composers and lets each card add directly", async () => {
    const wrapper = await openAt();
    // Active project cards and default-expanded zero-todo project section.
    expect(wrapper.findAll(".td-all > .td-all-card").map((c) => c.attributes("data-all-project"))).toEqual([A, B]);
    expect(wrapper.get(".td-all-empty-toggle").attributes("aria-expanded")).toBe("true");
    expect(wrapper.findAll(".td-all-empty-list .td-all-card").map((c) => c.attributes("data-all-project"))).toEqual([C]);

    // Placeholder is generic without repeating the project name.
    const cardB = wrapper.get(`[data-all-project="${B}"]`);
    expect(cardB.get(".td-all-placeholder").text()).toBe("添加待办…");

    // Collapse and re-expand the zero-todo section.
    await wrapper.get(".td-all-empty-toggle").trigger("click");
    expect(wrapper.find(".td-all-empty-list").exists()).toBe(false);
    await wrapper.get(".td-all-empty-toggle").trigger("click");
    expect(wrapper.findAll(".td-all-empty-list .td-all-card")).toHaveLength(1);

    // Add a todo inside active project B's card via Cmd/Ctrl+Enter.
    await cardB.get(".td-all-composer-trigger").trigger("click");
    const textareaB = cardB.get<HTMLTextAreaElement>(".td-all-textarea");
    expect(textareaB.attributes("placeholder")).toBe("添加待办…");
    await textareaB.setValue("bravo two");
    await textareaB.trigger("keydown", { key: "Enter", ctrlKey: true });
    await flushPromises();
    expect(ipc.todosAdd).toHaveBeenCalledWith(B, "bravo two", [], []);
    expect(textareaB.element.value).toBe("");

    // Add a todo inside zero-todo project C's card and promote it into active groups.
    const cardC = wrapper.get(`[data-all-project="${C}"]`);
    await cardC.get(".td-all-composer-trigger").trigger("click");
    const textareaC = cardC.get<HTMLTextAreaElement>(".td-all-textarea");
    await textareaC.setValue("first charlie todo");
    ipc.todosAllPending.mockImplementation(async () => [
      { key: A, entries: [todo("a1", "alpha one"), todo("a2", "alpha two")] },
      { key: B, entries: [todo("b1", "bravo one")] },
      { key: C, entries: [todo("created", "first charlie todo")] },
    ]);
    await cardC.get(".td-all-btn-add").trigger("click");
    await flushPromises();
    expect(ipc.todosAdd).toHaveBeenCalledWith(C, "first charlie todo", [], []);
    expect(wrapper.findAll(".td-all > .td-all-card").map((c) => c.attributes("data-all-project"))).toEqual([A, B, C]);
    expect(wrapper.find(".td-all-empty-sec").exists()).toBe(false);
    wrapper.unmount();
  });

  it("supports pasted images, picked files, and drag-dropped files inside a project card composer", async () => {
    const wrapper = await openAt();
    const cardA = wrapper.get(`[data-all-project="${A}"]`);
    await cardA.get(".td-all-composer-trigger").trigger("click");

    // Pick a file for project A.
    vi.mocked(openDialog).mockResolvedValueOnce(["/tmp/spec.md"]);
    await cardA.get(".td-all-composer-actions .td-all-btn").trigger("click");
    await flushPromises();
    expect(cardA.get(".reply-files").text()).toContain("spec.md");

    // Paste an image into project A's textarea (handled by the card, not the single-project handler).
    const png = new File(["png"], "clip.png", { type: "image/png" });
    const items = {
      0: { kind: "file", type: "image/png", getAsFile: () => png },
      length: 1,
    } as unknown as DataTransferItemList;
    cardA.get(".td-all-textarea").element.dispatchEvent(pasteEvent(items));
    await flushPromises();
    expect(ipc.todosAttachPastedImages).not.toHaveBeenCalled();
    expect(cardA.get(".thumb").attributes("title")).toBe("clip.png");

    // Drop a file onto project B's idle composer opens it with the file attached.
    const dropEl = wrapper.get(`[data-todo-file-drop="all-new:${B}"]`).element;
    const origElementFromPoint = document.elementFromPoint;
    document.elementFromPoint = vi.fn(() => dropEl);
    try {
      tauriEvents.dragDrop?.({ payload: { type: "drop", position: { x: 10, y: 10 }, paths: ["/tmp/drop.txt", "/tmp/photo.heic"] } });
      await flushPromises();
    } finally {
      document.elementFromPoint = origElementFromPoint;
    }
    const cardB = wrapper.get(`[data-all-project="${B}"]`);
    expect(cardB.get(".reply-files").text()).toContain("drop.txt");
    expect(ipc.localImagePrepare).toHaveBeenCalledWith("todo-scope", "/tmp/photo.heic", undefined, undefined, true);
    expect(cardB.get(".thumb img").attributes("src")).toContain("photo.heic");

    // Project A kept its draft while project B opened.
    await cardA.get(".td-all-textarea").setValue("with attachments");
    await cardA.get(".td-all-btn-add").trigger("click");
    await flushPromises();
    expect(ipc.todosAdd).toHaveBeenCalledWith(
      A,
      "with attachments",
      ["/tmp/spec.md"],
      [{ data: "data:image/png;base64,cG5n", mediaType: "image/png", filename: "clip.png" }]
    );
    wrapper.unmount();
  });

  it("shows all project cards directly when every project has zero pending todos", async () => {
    ipc.todosAllPending.mockImplementation(async () => []);
    const wrapper = await openAt();
    expect(wrapper.get(".empty-title").text()).toBe("暂无待办");
    expect(wrapper.findAll(".td-all-card").map((c) => c.attributes("data-all-project"))).toEqual([A, B, C]);
    expect(wrapper.find(".td-all-empty-sec").exists()).toBe(false);
    wrapper.unmount();
  });
});
