import { flushPromises, mount } from "@vue/test-utils";
import { open as openDialog } from "@tauri-apps/plugin-dialog";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { i18n } from "../i18n";
import ForkTaskView from "./ForkTaskView.vue";

type DragHandler = (event: {
  payload:
    | { type: "enter" | "over" | "drop"; position: { x: number; y: number }; paths: string[] }
    | { type: "leave" };
}) => void;

const mocks = vi.hoisted(() => ({
  dragHandler: null as DragHandler | null,
  gotoHandler: null as ((event: { payload: { session?: string } }) => void) | null,
  forkTaskInit: vi.fn(async () => ({
    theme: "light",
    lang: "en",
    popupSubmitKey: "cmdEnter",
    permissionPrompt: "agent-default",
    source: {
      sessionId: "sess-12345678",
      seq: 3,
      kind: "claude",
      title: "Base Session",
      cwd: "/project",
      state: "idle",
    },
  })),
  forkTaskLaunch: vi.fn(async () => {}),
  close: vi.fn(async () => {}),
}));

vi.mock("@tauri-apps/plugin-dialog", () => ({
  open: vi.fn(async (): Promise<string[] | null> => null),
}));
vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(async (name: string, handler: (event: { payload: { session?: string } }) => void) => {
    if (name === "forktask-goto") mocks.gotoHandler = handler;
    return () => {
      if (name === "forktask-goto") mocks.gotoHandler = null;
    };
  }),
}));
vi.mock("@tauri-apps/api/webviewWindow", () => ({
  getCurrentWebviewWindow: () => ({ close: mocks.close }),
}));
vi.mock("@tauri-apps/api/webview", () => ({
  getCurrentWebview: () => ({
    onDragDropEvent: vi.fn(async (handler: DragHandler) => {
      mocks.dragHandler = handler;
      return () => { mocks.dragHandler = null; };
    }),
  }),
}));
vi.mock("../lib/ipc", () => ({
  forkTaskInit: mocks.forkTaskInit,
  forkTaskLaunch: mocks.forkTaskLaunch,
  localImageCreateScope: vi.fn(async () => "scope-1"),
  localImageRead: vi.fn(async () => { throw new Error("no preview in jsdom"); }),
  localImageRevokeScope: vi.fn(async () => {}),
}));

describe("ForkTaskView attachments", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    mocks.dragHandler = null;
    window.history.replaceState({}, "", "/?session=sess-12345678");
  });

  afterEach(() => {
    window.history.replaceState({}, "", "/");
  });

  it("supports file picker, drag-drop with highlight, clipboard paste, and passes attachments to forkTaskLaunch", async () => {
    vi.mocked(openDialog).mockResolvedValueOnce(["/a/plan.md"]);
    const wrapper = mount(ForkTaskView, { global: { plugins: [i18n] } });
    await flushPromises();

    await wrapper.get('[data-testid="ft-attach-btn"]').trigger("click");
    await flushPromises();
    expect(wrapper.findAll(".reply-file .rf-name").map((n) => n.text())).toEqual(["plan.md"]);

    const composer = wrapper.get(".ft-composer");
    mocks.dragHandler?.({ payload: { type: "enter", position: { x: 10, y: 10 }, paths: ["/a/diff.patch"] } });
    await flushPromises();
    expect(composer.classes()).toContain("is-drop-target");

    mocks.dragHandler?.({ payload: { type: "drop", position: { x: 10, y: 10 }, paths: ["/a/diff.patch"] } });
    await flushPromises();
    expect(composer.classes()).not.toContain("is-drop-target");
    expect(wrapper.findAll(".reply-file .rf-name").map((n) => n.text())).toEqual(["plan.md", "diff.patch"]);

    const png = new File(["img"], "shot.png", { type: "image/png" });
    const pasteEvent = new Event("paste", { bubbles: true, cancelable: true }) as ClipboardEvent;
    Object.defineProperty(pasteEvent, "clipboardData", {
      value: { items: [{ kind: "file", type: "image/png", getAsFile: () => png }] },
    });
    composer.element.dispatchEvent(pasteEvent);
    await vi.waitFor(() => expect(wrapper.findAll(".thumb")).toHaveLength(1));

    await wrapper.get("#ft-task").setValue("Try alternate approach");
    await wrapper.get(".ft-launch").trigger("click");
    await flushPromises();

    expect(mocks.forkTaskLaunch).toHaveBeenCalledWith({
      session: "sess-12345678",
      permission: "agent-default",
      task: "Try alternate approach",
      filePaths: ["/a/plan.md", "/a/diff.patch"],
      pastedImages: [expect.objectContaining({ mediaType: "image/png", filename: "shot.png" })],
    });
    expect(mocks.close).toHaveBeenCalledOnce();
    wrapper.unmount();
  });

  it("discards a pending file picker result when the fork window retargets to another session", async () => {
    let resolveDialog!: (value: string[] | null) => void;
    vi.mocked(openDialog).mockReturnValueOnce(
      new Promise<string[] | null>((resolve) => {
        resolveDialog = resolve;
      }),
    );
    const wrapper = mount(ForkTaskView, { global: { plugins: [i18n] } });
    await flushPromises();

    const picking = wrapper.get('[data-testid="ft-attach-btn"]').trigger("click");
    mocks.gotoHandler?.({ payload: { session: "sess-99999999" } });
    await flushPromises();
    resolveDialog(["/old-session/secret.txt"]);
    await picking;
    await flushPromises();

    expect(wrapper.findAll(".reply-file")).toHaveLength(0);
    wrapper.unmount();
  });
});
