import { flushPromises, mount } from "@vue/test-utils";
import { afterEach, describe, expect, it, vi } from "vitest";
import { i18n } from "../../i18n";
import { agentsMessage, codexDesktopAttachments, type AgentMessageReceipt } from "../../lib/ipc";
import { fileToDataUrl } from "../../lib/theme";
import type { AgentRecord } from "../../lib/types";
import InteractSlot from "./InteractSlot.vue";
import { open as openDialog } from "@tauri-apps/plugin-dialog";

vi.mock("@tauri-apps/api/core", () => ({
  convertFileSrc: (token: string, scheme: string) => `${scheme}://localhost/${token}`,
}));

vi.mock("@tauri-apps/api/webview", () => ({
  getCurrentWebview: () => ({ onDragDropEvent: vi.fn(async () => vi.fn()) }),
}));
vi.mock("@tauri-apps/plugin-dialog", () => ({ open: vi.fn(async (): Promise<string[] | null> => null) }));
vi.mock("../../lib/ipc", () => ({
  agentsMessage: vi.fn(),
  codexDesktopAttachments: vi.fn(async () => []),
  localImageCreateScope: vi.fn(async () => "console-scope"),
  localImagePrepare: vi.fn(async (_scope: string, path: string) => ({ token: path, width: 10, height: 10 })),
  localImageReleaseAsset: vi.fn(async () => {}),
  localImageReleaseScope: vi.fn(async () => {}),
}));
vi.mock("../../lib/theme", () => ({ fileToDataUrl: vi.fn(async () => "") }));

const record: AgentRecord = {
  kind: "codex",
  sessionId: "session-1",
  startedAt: 1,
  lastActivity: 2,
  state: "working",
};

let globalStyles: HTMLStyleElement | undefined;
afterEach(() => {
  globalStyles?.remove();
  globalStyles = undefined;
  document.body.innerHTML = "";
});

describe("local console messages", () => {
  function composer(session = record) {
    const localSend = vi.fn<NonNullable<InstanceType<typeof InteractSlot>["$props"]["localSend"]>>().mockResolvedValue(undefined);
    const wrapper = mount(InteractSlot, {
      props: {
        record: session, localSend, submitBareEnter: true, pendingText: "",
        pendingCount: 0, pendingAttachmentCount: 0, newTaskSupported: false,
      },
      global: { plugins: [i18n] },
    });
    return { wrapper, localSend, input: wrapper.get("textarea"), send: wrapper.get(".send") };
  }

  it("keeps an uncertain append locked until reviewed and spends a rejected ID", async () => {
    const { wrapper, input, send, localSend } = composer();
    localSend.mockResolvedValueOnce({ status: "unknown", reason: "terminalLeftover", message: "Check terminal" })
      .mockResolvedValueOnce({ status: "rejected", reason: "offline" });
    await input.setValue("continue");
    await send.trigger("click");
    await flushPromises();
    expect(input.element.readOnly).toBe(true);
    expect(input.element.value).toBe("continue");
    expect(send.attributes("disabled")).toBeDefined();
    expect(wrapper.get('[role="alert"]').text()).toBe("Check terminal");
    await input.trigger("keydown", { key: "Enter" });
    expect(localSend).toHaveBeenCalledTimes(1);
    await wrapper.get(".pending-revoke").trigger("click");
    expect(input.element.readOnly).toBe(false);
    await send.trigger("click");
    await flushPromises();
    expect(wrapper.get('[role="alert"]').text()).toBe("offline");
    await send.trigger("click");
    await flushPromises();
    expect(new Set(localSend.mock.calls.map(call => call[3])).size).toBe(3);
    wrapper.unmount();
  });

  it.each(["terminalLeftover", "interrupted", "conflict"])("locks remote %s until review", async (error) => {
    const { wrapper, input, send } = composer({ ...record, hostId: "peer" });
    const remoteSend = vi.fn(async () => ({ ok: false, error, unresolved: true }));
    await wrapper.setProps({ remoteSend, hostOnline: true });
    await input.setValue("continue");
    await send.trigger("click");
    await flushPromises();
    expect(input.element.readOnly).toBe(true);
    expect(send.attributes("disabled")).toBeDefined();
    await input.trigger("keydown", { key: "Enter" });
    expect(remoteSend).toHaveBeenCalledTimes(1);
    await wrapper.get(".pending-revoke").trigger("click");
    expect(wrapper.emitted("clearRemoteReview")).toEqual([["peer::session-1"]]);
    expect(input.element.readOnly).toBe(false);
    expect(input.element.value).toBe("continue");
    expect(send.attributes("disabled")).toBeUndefined();
    wrapper.unmount();
  });

  it("offers review without a draft when a remote session goes offline and loses send capability", async () => {
    const remote = { ...record, hostId: "peer" };
    const { wrapper } = composer(remote);
    await wrapper.setProps({
      hostOnline: false,
      record: { ...remote, state: "ended", canInterject: { ok: false } },
      savedSendState: {
        draft: "", attachments: { paths: [], pasted: [], pastedSequence: 0 },
        busy: false, error: "Timed out", pending: null, direct: null, localPending: null, remoteUnknown: true,
      },
    });
    const review = wrapper.get(".pending-revoke");
    expect(review.text()).toBe(i18n.global.t("desktop.checked"));
    await review.trigger("click");
    expect(wrapper.emitted("clearRemoteReview")).toEqual([["peer::session-1"]]);
    expect(wrapper.find(".pending-revoke").exists()).toBe(false);
    expect(wrapper.find("textarea").exists()).toBe(false);
    wrapper.unmount();
  });

  it("drops the queued receipt if the hook drained the queue before the local refresh", async () => {
    const { wrapper, input, send, localSend } = composer();
    localSend.mockResolvedValueOnce({
      status: "accepted", delivery: { status: "hookQueued", tier: "losslessHook", pending: 1 },
    });
    await input.setValue("already consumed");
    await send.trigger("click");
    await flushPromises();
    expect(input.element.value).toBe("");
    expect(wrapper.find('[role="status"]').exists()).toBe(false);
    wrapper.unmount();
  });

  describe.each(["localSend", "sendDirect"])("%s receipts", (path) => {
    const direct = path === "sendDirect";
    const session: AgentRecord = direct ? { ...record, state: "idle", canMessage: true } : record;

    it.each([
      [{ status: "delivered", tier: "nativeProtocol", transport: "codexCli" }, "Sent natively."],
      [{ status: "nativeQueued", tier: "nativeProtocol", transport: "codexCli" }, "Queued in the agent."],
      [{ status: "delivered", tier: "rexTerminal", transport: "rexTerminal" }, "Sent via terminal."],
      [{ status: "nativeQueued", tier: "rexTerminal", transport: "rexTerminal" }, "Sent via terminal."],
      [{ status: "hookQueued", tier: "losslessHook", pending: 1 }, "Queued for the next hook."],
      [{ status: "hookQueued", tier: "hookDeny", pending: 1 }, "Queued for the next hook."],
    ] as const)("shows the receipt for %o", async (delivery, expected) => {
      const { wrapper, input, send, localSend } = composer(session);
      const receipt: AgentMessageReceipt = { status: "accepted", delivery };
      if (direct) vi.mocked(agentsMessage).mockResolvedValueOnce(receipt);
      else localSend.mockResolvedValueOnce(receipt);
      const queued = !direct && delivery.status === "hookQueued";
      if (queued) await wrapper.setProps({ pendingCount: 1, pendingText: "continue" });
      await input.setValue("continue");
      await send.trigger("click");
      await flushPromises();
      expect(wrapper.get('[role="status"]').text()).toBe(expected);
      expect(input.element.value).toBe("");
      expect(wrapper.find(".ij-pending").exists()).toBe(queued);
      wrapper.unmount();
    });

    it("never reports a consumed hook receipt as queued even if another message is pending", async () => {
      const { wrapper, input, send, localSend } = composer(session);
      const receipt: AgentMessageReceipt = {
        status: "accepted", delivery: { status: "hookQueued", tier: "losslessHook", pending: 0 },
      };
      if (direct) vi.mocked(agentsMessage).mockResolvedValueOnce(receipt);
      else localSend.mockResolvedValueOnce(receipt);
      await wrapper.setProps({ pendingCount: 1, pendingText: "another message" });
      await input.setValue("replayed");
      await send.trigger("click");
      await flushPromises();
      expect(input.element.value).toBe("");
      expect(wrapper.text()).not.toContain(i18n.global.t("console.receiptHookQueued"));
      expect(wrapper.get(".pending-text").text()).toBe("another message");
      wrapper.unmount();
    });

    it("keeps the draft editable after rejection", async () => {
      const { wrapper, input, send, localSend } = composer(session);
      if (direct) {
        vi.mocked(agentsMessage).mockResolvedValueOnce({ status: "rejected", reason: "notFound", message: "Session gone" });
      } else {
        localSend.mockResolvedValueOnce({ status: "rejected", message: "Session gone" });
      }
      await input.setValue("continue");
      await send.trigger("click");
      await flushPromises();
      expect(wrapper.get('[role="alert"]').text()).toBe("Session gone");
      expect(wrapper.find('[role="status"]').exists()).toBe(false);
      expect(input.element.value).toBe("continue");
      expect(input.element.readOnly).toBe(false);
      wrapper.unmount();
    });
  });

  it.each([undefined, { connected: false }])("queues an eligible idle session with desktop %o", async (desktop) => {
    const { wrapper, input, send, localSend } = composer({
      ...record, state: "idle", desktop, canInterject: { ok: true },
    });
    await input.setValue("continue");
    await send.trigger("click");
    await flushPromises();
    expect(localSend).toHaveBeenCalledWith("continue", [], [], expect.any(String));
    expect(input.element.value).toBe("");
    wrapper.unmount();
  });

  it("explains why a disconnected idle desktop cannot accept messages", async () => {
    const { wrapper } = composer();
    await wrapper.setProps({
      record: {
        ...record, state: "idle", desktop: { connected: false },
        canInterject: { ok: false, reason: "desktopDisconnected" },
      },
    });
    expect(wrapper.find("textarea").exists()).toBe(false);
    expect(wrapper.get(".interact-hint").text()).toBe(i18n.global.t("console.desktopDisconnectedHint"));
    wrapper.unmount();
  });

  it("preserves unsent draft, attachment and delivery error when capability is lost", async () => {
    const { wrapper, input, send } = composer({
      ...record, state: "idle", canMessage: true, canInterject: { ok: true },
    });
    vi.mocked(agentsMessage).mockResolvedValueOnce({
      status: "rejected", reason: "desktopDisconnected", message: "Desktop disconnected",
    });
    await input.setValue("keep this draft");
    vi.mocked(openDialog).mockResolvedValueOnce(["/tmp/notes.txt"]);
    await wrapper.get(".composer-bar .ws-icon-btn").trigger("click");
    await flushPromises();
    await send.trigger("click");
    await flushPromises();
    expect(wrapper.get('[role="alert"]').text()).toBe("Desktop disconnected");

    await wrapper.setProps({
      record: {
        ...record, state: "idle", desktop: { connected: false },
        canInterject: { ok: false, reason: "desktopDisconnected" },
      },
    });
    expect(wrapper.get('[role="status"]').text()).toBe(i18n.global.t("console.desktopDisconnectedHint"));
    expect(wrapper.get('[role="alert"]').text()).toBe("Desktop disconnected");
    expect(input.element.value).toBe("keep this draft");
    expect(wrapper.get(".reply-file").text()).toContain("notes.txt");
    expect(send.attributes("disabled")).toBeDefined();

    // Clearing the draft and attachment collapses the composer while keeping the rejection error visible.
    await input.setValue("");
    await wrapper.get(".reply-file button").trigger("click");
    await flushPromises();
    expect(wrapper.find("textarea").exists()).toBe(false);
    expect(wrapper.get('[role="alert"]').text()).toBe("Desktop disconnected");
    wrapper.unmount();
  });

  it.each(["local", "mac-a"])("hides the composer and new task link while control starts on %s", async (hostId) => {
    const { wrapper } = composer();
    await wrapper.setProps({
      record: {
        ...record, hostId, state: "idle", cwd: "/project", canMessage: true,
        canInterject: { ok: false, reason: "controlStarting" },
      },
      hostOnline: true, newTaskSupported: true,
    });
    expect(wrapper.find("textarea").exists()).toBe(false);
    expect(wrapper.get(".interact-hint").text()).toBe(i18n.global.t("console.controlStartingHint"));
    expect(wrapper.find("a").exists()).toBe(false);
    wrapper.unmount();
  });

  it("keeps queued messages revocable when the composer becomes unavailable", async () => {
    const { wrapper } = composer();
    await wrapper.setProps({
      record: { ...record, state: "idle", canInterject: { ok: false, reason: "idleUnsupported" } },
      pendingCount: 1, pendingText: "continue", pendingAttachmentCount: 2,
    });
    expect(wrapper.find("textarea").exists()).toBe(false);
    const queue = wrapper.get(".ij-pending");
    expect(queue.get(".pending-badge").text()).toContain("1");
    expect(queue.get(".pending-attachments").text()).toContain("2");
    expect(queue.get(".pending-text").text()).toBe("continue");
    await queue.get(".pending-revoke").trigger("click");
    expect(wrapper.emitted("revoke")).toHaveLength(1);
    wrapper.unmount();
  });

  it("shows revoke only while the queue reports pending entries", async () => {
    const { wrapper } = composer({ ...record, desktop: { connected: true } });
    await wrapper.setProps({ pendingCount: 1, pendingText: "continue" });
    await wrapper.get(".ij-pending .pending-revoke").trigger("click");
    expect(wrapper.emitted("revoke")).toHaveLength(1);
    await wrapper.setProps({ pendingCount: 0 });
    expect(wrapper.find(".ij-pending").exists()).toBe(false);
    wrapper.unmount();
  });

  it("offers the working Grok composer locally and honors remote capabilities", async () => {
    const grok = { ...record, kind: "grok" } as const;
    const { wrapper, input, send, localSend } = composer(grok);
    await input.setValue("check logs");
    await send.trigger("click");
    await flushPromises();
    expect(localSend).toHaveBeenCalledWith("check logs", [], [], expect.any(String));
    expect(wrapper.find('[role="status"]').exists()).toBe(false);
    const remote = { ...grok, hostId: "mac-a" };
    await wrapper.setProps({ record: remote, hostOnline: true });
    expect(wrapper.find("textarea").exists()).toBe(true);
    await wrapper.setProps({ record: { ...remote, canInterject: { ok: false } } });
    expect(wrapper.find("textarea").exists()).toBe(false);
    wrapper.unmount();
  });

  it("locks the draft during the write and keeps the text, file and pasted image for retry on failure", async () => {
    const { wrapper, localSend, input, send } = composer();
    let rejectWrite!: (error: Error) => void;
    localSend.mockImplementationOnce(() => new Promise<void>((_, reject) => { rejectWrite = reject; }));
    await input.setValue("  check this  ");
    vi.mocked(openDialog).mockResolvedValueOnce(["/tmp/notes.txt"]);
    await wrapper.get(".composer-bar .ws-icon-btn").trigger("click");
    const image = { data: "data:image/png;base64,AA==", mediaType: "image/png", filename: "note.png" };
    const materialized = ["/tmp/notes.txt", "/tmp/materialized.png"];
    vi.mocked(codexDesktopAttachments).mockClear().mockResolvedValueOnce(materialized);
    vi.mocked(fileToDataUrl).mockResolvedValueOnce(image.data);
    const file = new File(["image"], image.filename, { type: image.mediaType });
    await input.trigger("paste", {
      clipboardData: { items: [{ kind: "file", type: file.type, getAsFile: () => file }] },
    });
    await flushPromises();

    await send.trigger("click");
    expect(input.element.readOnly).toBe(true);
    expect(input.element.value).toBe("  check this  ");
    expect(send.attributes("disabled")).toBeDefined();
    await input.trigger("keydown", { key: "Enter" });
    expect(localSend).toHaveBeenCalledTimes(1);
    expect(codexDesktopAttachments).toHaveBeenCalledWith(["/tmp/notes.txt"], [image]);
    expect(localSend).toHaveBeenCalledWith("check this", materialized, [], expect.any(String));
    expect(wrapper.emitted("send")).toBeUndefined();

    rejectWrite(new Error("Missing attachment"));
    await flushPromises();
    expect(wrapper.get('[role="alert"]').text()).toBe("Missing attachment");
    expect(input.element.readOnly).toBe(true);
    expect(input.element.value).toBe("  check this  ");
    expect(wrapper.get(".reply-file").text()).toContain("notes.txt");
    expect(wrapper.get(".thumb img").attributes("src")).toBe(image.data);

    await send.trigger("click");
    await flushPromises();
    expect(codexDesktopAttachments).toHaveBeenCalledTimes(1);
    expect(localSend).toHaveBeenNthCalledWith(2, "check this", materialized, [], localSend.mock.calls[0][3]);
    expect(wrapper.find('[role="alert"]').exists()).toBe(false);
    expect(input.element.value).toBe("");
    expect(wrapper.find(".composer-attachments").exists()).toBe(false);
    wrapper.unmount();
  });

  it("sends an attachment alone through the local hook for a disconnected working desktop", async () => {
    const { wrapper, localSend, send } = composer();
    await wrapper.setProps({ record: { ...record, desktop: { connected: false } } });
    vi.mocked(openDialog).mockResolvedValueOnce(["/tmp/notes.txt"]);
    await wrapper.get(".composer-bar .ws-icon-btn").trigger("click");
    await flushPromises();
    await send.trigger("click");
    await flushPromises();
    expect(localSend).toHaveBeenCalledWith("", ["/tmp/notes.txt"], [], expect.any(String));
    expect(wrapper.find(".composer-attachments").exists()).toBe(false);
    wrapper.unmount();
  });

  it.each(["success", "failure"])("ignores a late %s after switching sessions in the same slot", async (outcome) => {
    const { wrapper, localSend, input, send } = composer();
    let finish!: () => void;
    localSend.mockImplementationOnce(() => new Promise<void>((resolve, reject) => {
      finish = outcome === "success" ? resolve : () => reject("Previous session failed");
    })).mockRejectedValueOnce("Current session failed");
    await input.setValue("first draft");
    await send.trigger("click");
    await wrapper.setProps({ record: { ...record, sessionId: "session-2" }, savedDraft: "second draft" });
    expect(input.element.readOnly).toBe(false);
    await send.trigger("click");
    await flushPromises();
    expect(wrapper.get('[role="alert"]').text()).toBe("Current session failed");

    finish();
    await flushPromises();
    expect(input.element.value).toBe("second draft");
    expect(wrapper.get('[role="alert"]').text()).toBe("Current session failed");
    wrapper.unmount();
  });
});

describe("InteractSlot composer", () => {
  it.each(["idle", "ended"] as const)(
    "offers a message and sends it remotely when an %s session allows interjection",
    async (state) => {
      const remoteSend = vi.fn(async () => ({ ok: true }));
      const wrapper = mount(InteractSlot, {
        props: {
          record: { ...record, state, hostId: "mac-a", canInterject: { ok: true } },
          hostOnline: true, remoteSend, submitBareEnter: true, pendingText: "",
          pendingCount: 0, pendingAttachmentCount: 0, newTaskSupported: false,
        },
        global: { plugins: [i18n] },
      });
      const input = wrapper.get("textarea");
      expect(input.attributes("placeholder")).toBe(i18n.global.t("console.messagePlaceholder"));
      await input.setValue("continue");
      await wrapper.get(".send").trigger("click");
      await flushPromises();
      expect(remoteSend).toHaveBeenCalledWith("continue", [], []);
      expect(input.element.value).toBe("");
      wrapper.unmount();
    },
  );

  it("draws one card with a text input and a vector attachment action", async () => {
    const wrapper = mount(InteractSlot, {
      props: {
        record,
        submitBareEnter: false,
        pendingText: "",
        pendingCount: 0,
        pendingAttachmentCount: 0,
        newTaskSupported: false,
      },
      attachTo: document.body,
      global: { plugins: [i18n] },
    });
    await flushPromises();

    expect(wrapper.get(".composer .composer-input").element.tagName.toLowerCase()).toBe("textarea");
    expect(wrapper.get(".composer .composer-attach svg").element.tagName.toLowerCase()).toBe("svg");
    expect(wrapper.find(".attach-button").exists()).toBe(false);
    expect(wrapper.text()).not.toContain("📎");
    wrapper.unmount();
  });

  it("keeps the attachment button in the composer when the popup stylesheet is loaded globally", async () => {
    const { readFileSync } = await vi.importActual<{ readFileSync(path: string, encoding: "utf8"): string }>("node:fs");
    globalStyles = document.createElement("style");
    globalStyles.textContent = ["src/views/popup/popup.css", "src/views/console/shell.css"]
      .map(path => readFileSync(path, "utf8")).join("\n");
    document.head.append(globalStyles);

    const wrapper = mount(InteractSlot, {
      props: { record, submitBareEnter: false, pendingText: "", pendingCount: 0, pendingAttachmentCount: 0, newTaskSupported: false },
      attachTo: document.body,
      global: { plugins: [i18n] },
    });
    await flushPromises();
    const button = wrapper.get(".composer-bar .composer-attach");
    expect(button.classes()).not.toContain("img-btn");
    expect(getComputedStyle(button.element).display).toBe("inline-flex");
    expect(getComputedStyle(button.element).position).not.toBe("absolute");
    wrapper.unmount();
  });

  it("handles image failures in the shared Interject composer without changing sent file paths", async () => {
    vi.mocked(openDialog).mockResolvedValueOnce(["/tmp/a.png"]);
    const wrapper = mount(InteractSlot, {
      props: { record, submitBareEnter: false, pendingText: "", pendingCount: 0, pendingAttachmentCount: 0, newTaskSupported: false },
      attachTo: document.body,
      global: { plugins: [i18n] },
    });
    await flushPromises();
    await wrapper.get(".composer-attach").trigger("click");
    await flushPromises();
    expect(wrapper.get(".thumb img").attributes("src")).toBe("askhuman-image://localhost//tmp/a.png");
    await wrapper.get(".thumb img").trigger("error");
    await flushPromises();
    expect(wrapper.find(".thumb").exists()).toBe(false);
    expect(wrapper.get(".reply-files").text()).toContain("a.png");
    await wrapper.get(".send").trigger("click");
    await flushPromises();
    expect(wrapper.emitted("send")).toEqual([["", ["/tmp/a.png"], []]]);
    wrapper.unmount();
  });
  const antigravity = (patch: Partial<AgentRecord>) =>
    mount(InteractSlot, {
      props: { record: { ...record, kind: "antigravity", ...patch }, submitBareEnter: false,
        pendingText: "", pendingCount: 0, pendingAttachmentCount: 0, newTaskSupported: false },
      global: { plugins: [i18n] },
    });
  it("offers a working Antigravity session the composer: its hook carries the message", () => {
    const wrapper = antigravity({ state: "working" });
    expect(wrapper.find("textarea").exists()).toBe(true);
    wrapper.unmount();
  });
  it.each(["idle", "ended"] as const)(
    "offers no composer for an Antigravity session in state %s that the daemon cannot message",
    (state) => {
      const wrapper = antigravity({ state });
      expect(wrapper.find("textarea").exists()).toBe(false);
      expect(wrapper.text()).toContain(i18n.global.t(state === "idle" ? "console.idleHint" : "console.endedHint"));
      wrapper.unmount();
    },
  );
  it.each(["idle", "ended"] as const)(
    "offers an Antigravity session in state %s the composer once the daemon says it can be messaged",
    (state) => {
      const wrapper = antigravity({ state, canMessage: true });
      expect(wrapper.find("textarea").exists()).toBe(true);
      wrapper.unmount();
    },
  );

  it("uses the hook-specific placeholder only for working Cursor sessions and generic message copy for multi-tier agents", () => {
    const workingCodex = mount(InteractSlot, {
      props: { record: { ...record, kind: "codex", state: "working" }, submitBareEnter: false,
        pendingText: "", pendingCount: 0, pendingAttachmentCount: 0, newTaskSupported: false },
      global: { plugins: [i18n] },
    });
    expect(workingCodex.get("textarea").attributes("placeholder")).toBe(i18n.global.t("console.messagePlaceholder"));
    workingCodex.unmount();

    const workingCursor = mount(InteractSlot, {
      props: { record: { ...record, kind: "cursor", state: "working" }, submitBareEnter: false,
        pendingText: "", pendingCount: 0, pendingAttachmentCount: 0, newTaskSupported: false },
      global: { plugins: [i18n] },
    });
    expect(workingCursor.get("textarea").attributes("placeholder")).toBe(i18n.global.t("console.composerPlaceholder"));
    workingCursor.unmount();
  });

  it("re-translates the active delivery receipt when the UI language changes", async () => {
    const localSend = vi.fn(async (): Promise<AgentMessageReceipt> => ({
      status: "accepted",
      delivery: { status: "delivered", tier: "nativeProtocol", transport: "codexCli" },
    }));
    const wrapper = mount(InteractSlot, {
      props: { record, submitBareEnter: false, pendingText: "", pendingCount: 0, pendingAttachmentCount: 0,
        newTaskSupported: false, localSend },
      global: { plugins: [i18n] },
    });
    await wrapper.get("textarea").setValue("continue");
    await wrapper.get(".send").trigger("click");
    await flushPromises();
    expect(wrapper.get('[role="status"]').text()).toBe("Sent natively.");
    i18n.global.locale.value = "zh";
    await flushPromises();
    expect(wrapper.get('[role="status"]').text()).toBe("已通过原生通道发送。");
    i18n.global.locale.value = "en";
    wrapper.unmount();
  });

  it("clears a hook-queued receipt on revoke or when the pending queue drains to zero", async () => {
    const localSend = vi.fn(async (): Promise<AgentMessageReceipt> => ({
      status: "accepted",
      delivery: { status: "hookQueued", tier: "losslessHook", pending: 1 },
    }));
    const wrapper = mount(InteractSlot, {
      props: { record, submitBareEnter: false, pendingText: "", pendingCount: 0, pendingAttachmentCount: 0,
        newTaskSupported: false, localSend },
      global: { plugins: [i18n] },
    });
    await wrapper.get("textarea").setValue("hold on");
    await wrapper.setProps({ pendingCount: 1, pendingText: "hold on" });
    await wrapper.get(".send").trigger("click");
    await flushPromises();
    expect(wrapper.get('[role="status"]').text()).toBe("Queued for the next hook.");

    // Revoking immediately clears the queued receipt and emits revoke.
    await wrapper.get(".pending-revoke").trigger("click");
    expect(wrapper.emitted("revoke")).toHaveLength(1);
    expect(wrapper.find('[role="status"]').exists()).toBe(false);

    // Draining pendingCount 1 -> 0 externally (e.g. consumed by a hook) also clears it.
    await wrapper.setProps({ pendingCount: 0, pendingText: "" });
    await wrapper.get("textarea").setValue("second");
    await wrapper.setProps({ pendingCount: 1, pendingText: "second" });
    await wrapper.get(".send").trigger("click");
    await flushPromises();
    expect(wrapper.get('[role="status"]').text()).toBe("Queued for the next hook.");
    await wrapper.setProps({ pendingCount: 0, pendingText: "" });
    expect(wrapper.find('[role="status"]').exists()).toBe(false);
    wrapper.unmount();
  });
});
