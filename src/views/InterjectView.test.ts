import { flushPromises, mount, type VueWrapper } from "@vue/test-utils";
import { afterEach, expect, it, vi } from "vitest";
import { i18n } from "../i18n";
import { connectDesktopV7, type DesktopV7Client, type DesktopV7Event } from "../lib/desktopV7";
import { codexDesktopAttachments, interjectAppend, interjectInit, interjectSubmit } from "../lib/ipc";
import InterjectView from "./InterjectView.vue";

vi.mock("../SecondaryApp.vue", () => ({
  windowLiveSettings: () => ({ themeApplied: true, languageApplied: true }),
}));
vi.mock("../lib/desktopV7", async (original) => ({
  ...await original<typeof import("../lib/desktopV7")>(),
  connectDesktopV7: vi.fn(),
}));
vi.mock("../lib/ipc", () => ({
  codexDesktopAttachments: vi.fn(), interjectAppend: vi.fn(), interjectInit: vi.fn(), interjectSubmit: vi.fn(),
}));
vi.mock("../lib/theme", () => ({ fileToDataUrl: async () => "data:image/png;base64,AA==" }));
vi.mock("@tauri-apps/api/webview", () => ({
  getCurrentWebview: () => ({ onDragDropEvent: async () => vi.fn() }),
}));
const closeWindow = vi.hoisted(() => vi.fn(async () => {}));
vi.mock("@tauri-apps/api/webviewWindow", () => ({
  getCurrentWebviewWindow: () => ({ close: closeWindow }),
}));
vi.mock("@tauri-apps/plugin-dialog", () => ({ open: async () => ["/tmp/notes.txt"] }));

let wrapper: VueWrapper;
const send = vi.fn<DesktopV7Client["send"]>();
let emit: (event: DesktopV7Event) => void;

afterEach(() => {
  wrapper.unmount();
  vi.clearAllMocks();
});

async function openEditor(host = "local") {
  const url = window.location.href;
  window.history.replaceState(null, "", `?session=sample&targetHost=${host}`);
  wrapper = mount(InterjectView, { global: { plugins: [i18n] } });
  window.history.replaceState(null, "", url);
  await flushPromises();
}

async function respond(body: Record<string, unknown>, echoId = true) {
  const { opId } = send.mock.calls[send.mock.calls.length - 1][0];
  emit({
    event: "interjectResult",
    hostId: "peer",
    opId: opId as string,
    body: echoId && body.clientMsgId === undefined ? { ...body, clientMsgId: opId } : body,
  });
  await flushPromises();
}

async function remoteEditor(editable = 1, legacy = false) {
  vi.mocked(connectDesktopV7).mockResolvedValueOnce({
    send: send.mockResolvedValue(undefined),
    uploadFiles: async () => ["upload-id"],
    onEvent(handler) { emit = handler; return vi.fn(); },
    close: vi.fn(),
  });
  await openEditor("peer");
  expect(send.mock.calls[0][0].operation).toEqual({ kind: "query", editable: true });
  await respond(
    legacy ? { pending: 1, text: "queued" } : { pending: 3, editable, text: editable ? "queued" : "", revision: 0 },
    !legacy,
  );
}

async function submit() {
  await wrapper.get(".btn-primary").trigger("click");
  await flushPromises();
}

async function review() {
  expect(wrapper.get("textarea").element.disabled).toBe(true);
  expect(wrapper.get(".img-btn").attributes("disabled")).toBeDefined();
  expect(wrapper.get(".btn-primary").attributes("disabled")).toBeDefined();
  expect(wrapper.get(".review").text()).toBe(i18n.global.t("desktop.checked"));
  await wrapper.get(".review").trigger("click");
  expect(wrapper.get("textarea").element.disabled).toBe(false);
  expect(wrapper.find('[role="alert"]').exists()).toBe(false);
}

it("replaces editable entries with revised text and uploaded files", async () => {
  await remoteEditor();
  expect(wrapper.get("textarea").element.value).toBe("queued");
  await wrapper.get("textarea").setValue(" revised ");
  await wrapper.get(".img-btn").trigger("click");
  await flushPromises();
  await submit();
  expect(send.mock.calls[1][0].operation).toEqual({
    kind: "replace", text: "revised", files: ["upload-id"], expectedRevision: 0,
  });
  await respond({ status: "rejected", reason: "queueChanged" });
  expect(wrapper.get("textarea").element.value).toBe(" revised ");
  expect(wrapper.get(".reply-file").text()).toContain("notes.txt");
  expect(wrapper.get('[role="alert"]').text()).toBe("queueChanged");
  expect(wrapper.find(".review").exists()).toBe(false);
  await wrapper.get(".reload-queue").trigger("click");
  expect(send.mock.calls[2][0].operation).toEqual({ kind: "query", editable: true });
  await respond({ pending: 5, editable: 2, revision: 8, text: "changed elsewhere" });
  expect(wrapper.get("textarea").element.value).toBe("changed elsewhere\n\nrevised");
  expect(wrapper.get(".reply-file").text()).toContain("notes.txt");
  expect(wrapper.find(".reload-queue").exists()).toBe(false);
  expect(wrapper.find('[role="alert"]').exists()).toBe(false);
  await submit();
  expect(send.mock.calls[3][0].operation).toEqual({
    kind: "replace", text: "changed elsewhere\n\nrevised", files: ["upload-id"], expectedRevision: 8,
  });
  await respond({ status: "ok" });
  expect(closeWindow).toHaveBeenCalledOnce();
});

it("treats a revision without echoed query ID as a legacy bridge", async () => {
  vi.mocked(connectDesktopV7).mockResolvedValueOnce({
    send: send.mockResolvedValue(undefined),
    uploadFiles: async () => ["upload-id"],
    onEvent(handler) { emit = handler; return vi.fn(); },
    close: vi.fn(),
  });
  await openEditor("peer");
  // Simulates an older local daemon stripping clientMsgId/editable while upgraded Origin returns revision.
  await respond({ pending: 1, editable: 1, revision: 3, text: "queued" }, false);
  await wrapper.get("textarea").setValue(" ");
  await submit();
  expect(send.mock.calls[1][0].operation).toEqual({ kind: "clear" });
  await respond({ status: "ok" }, false);
});

it("refuses legacy clear when an uncorroborated response reports protected entries", async () => {
  vi.mocked(connectDesktopV7).mockResolvedValueOnce({
    send: send.mockResolvedValue(undefined),
    uploadFiles: async () => ["upload-id"],
    onEvent(handler) { emit = handler; return vi.fn(); },
    close: vi.fn(),
  });
  await openEditor("peer");
  await respond({ pending: 1, editable: 0, revision: 4, text: "" }, false);
  expect((wrapper.get(".btn-primary").element as HTMLButtonElement).disabled).toBe(true);
  await wrapper.get("textarea").setValue("follow up");
  await submit();
  expect(send.mock.calls[1][0].operation).toEqual({ kind: "send", text: "follow up", files: [] });
  await respond({ status: "queued" }, false);
});

it("keeps a timed-out remote operation ID across a subsequent offline admission error", async () => {
  await remoteEditor(0);
  await wrapper.get("textarea").setValue("continue");
  await submit();
  const first = send.mock.calls[1][0];
  emit({ event: "operationError", hostId: "peer", opId: first.opId as string, error: "timeout" });
  await flushPromises();
  await submit();
  expect(send.mock.calls[2][0].opId).toBe(first.opId);
  emit({ event: "operationError", hostId: "peer", opId: first.opId as string, error: "host offline" });
  await flushPromises();
  await submit();
  expect(send.mock.calls[3][0].opId).toBe(first.opId);
  await respond({ status: "delivered" });
});

it("clears only the editable snapshot with an empty replace", async () => {
  await remoteEditor();
  await wrapper.get("textarea").setValue(" ");
  await submit();
  expect(send.mock.calls[1][0].operation).toEqual({
    kind: "replace", text: "", files: [], expectedRevision: 0,
  });
  await respond({ status: "ok" });
});

it("sends when only protected entries exist and gates remote terminalLeftover", async () => {
  await remoteEditor(0);
  await wrapper.get("textarea").setValue("continue");
  await submit();
  const first = send.mock.calls[1][0];
  expect(first.operation).toEqual({ kind: "send", text: "continue", files: [] });
  await respond({ status: "unknown", reason: "terminalLeftover" });
  await review();
  await submit();
  expect(send.mock.calls[2][0].opId).not.toBe(first.opId);
  await respond({ status: "delivered" });
});

it("pins the local revision, retries a lost reply and gates terminalLeftover", async () => {
  vi.mocked(interjectInit).mockResolvedValueOnce({
    theme: "light", lang: "en", entries: 1, text: "queued", revision: 42, attachments: [],
  });
  const submitLocal = vi.mocked(interjectSubmit)
    .mockRejectedValueOnce(new Error("lost reply"))
    .mockResolvedValueOnce({ status: "unknown", reason: "terminalLeftover", message: "Check terminal" })
    .mockResolvedValueOnce({ status: "rejected", reason: "queueChanged" });
  await openEditor();
  await submit();
  expect(submitLocal).toHaveBeenCalledWith("sample", "queued", [], [], {
    operationId: expect.any(String), expectedRevision: 42,
  });
  await submit();
  expect(submitLocal.mock.calls[1]).toEqual(submitLocal.mock.calls[0]);
  expect(wrapper.get('[role="alert"]').text()).toBe("Check terminal");
  await review();
  await submit();
  expect(submitLocal.mock.calls[2][4]?.operationId).not.toBe(submitLocal.mock.calls[0][4]?.operationId);
  expect(wrapper.get('[role="alert"]').text()).toBe("queueChanged");
});

it.each([
  { text: "", attach: false, operation: { kind: "clear" } },
  { text: "edit", attach: false, operation: { kind: "replace", text: "edit" } },
  { text: "edit", attach: true, operation: { kind: "send", text: "edit", files: ["upload-id"] } },
])("uses legacy $operation.kind when the peer omits revision", async ({ text, attach, operation }) => {
  await remoteEditor(1, true);
  await wrapper.get("textarea").setValue(text);
  if (attach) {
    await wrapper.get(".img-btn").trigger("click");
    await flushPromises();
  }
  await submit();
  expect(send.mock.calls[1][0].operation).toEqual(operation);
  await respond({ status: "ok" });
});

const emptyQueue = { theme: "light", lang: "en", entries: 0, text: "", revision: 4 } as const;

it("appends a fresh local draft and closes only after acceptance", async () => {
  vi.mocked(interjectInit).mockResolvedValueOnce({ ...emptyQueue, attachments: [] });
  vi.mocked(interjectAppend).mockResolvedValueOnce({ status: "accepted" });
  await openEditor();
  await wrapper.get("textarea").setValue(" continue ");
  await submit();
  expect(interjectAppend).toHaveBeenCalledWith("sample", "continue", [], [], expect.any(String));
  expect(interjectSubmit).not.toHaveBeenCalled();
  expect(codexDesktopAttachments).not.toHaveBeenCalled();
  expect(closeWindow).toHaveBeenCalledOnce();
});

it("materializes a pasted image once across a lost local reply", async () => {
  vi.mocked(interjectInit).mockResolvedValueOnce({ ...emptyQueue, attachments: [], entries: 1, text: "queued" });
  vi.mocked(codexDesktopAttachments).mockResolvedValueOnce(["/tmp/paste.png"]);
  const submitLocal = vi.mocked(interjectSubmit)
    .mockRejectedValueOnce(new Error("lost reply"))
    .mockResolvedValueOnce({ status: "accepted" });
  await openEditor();
  const file = new File(["image"], "note.png", { type: "image/png" });
  await wrapper.get("textarea").trigger("paste", {
    clipboardData: { items: [{ kind: "file", type: file.type, getAsFile: () => file }] },
  });
  await flushPromises();
  await submit();
  await submit();
  expect(codexDesktopAttachments).toHaveBeenCalledOnce();
  expect(submitLocal.mock.calls[0]).toEqual(["sample", "queued", ["/tmp/paste.png"], [], {
    operationId: expect.any(String), expectedRevision: 4,
  }]);
  expect(submitLocal.mock.calls[1]).toEqual(submitLocal.mock.calls[0]);
});

it("reloads a drained local queue and appends the preserved draft and attachment", async () => {
  vi.mocked(interjectInit)
    .mockResolvedValueOnce({ ...emptyQueue, attachments: [], entries: 1, text: "old" })
    .mockResolvedValueOnce({ ...emptyQueue, attachments: [], revision: 5 });
  vi.mocked(interjectSubmit).mockResolvedValueOnce({ status: "rejected", reason: "queueChanged" });
  vi.mocked(interjectAppend).mockResolvedValueOnce({ status: "accepted" });
  await openEditor();
  await wrapper.get("textarea").setValue("my edit");
  await wrapper.get(".img-btn").trigger("click");
  await flushPromises();
  await submit();
  expect(closeWindow).not.toHaveBeenCalled();
  expect(wrapper.get(".reload-queue").text()).toBe(i18n.global.t("interject.reloadQueue"));
  await wrapper.get(".reload-queue").trigger("click");
  await flushPromises();
  expect(wrapper.get("textarea").element.value).toBe("my edit");
  expect(wrapper.get(".reply-file").text()).toContain("notes.txt");
  expect(wrapper.find(".reload-queue").exists()).toBe(false);
  await submit();
  expect(interjectAppend).toHaveBeenCalledWith("sample", "my edit", ["/tmp/notes.txt"], [], expect.any(String));
  expect(closeWindow).toHaveBeenCalledOnce();
});
