import { flushPromises, mount } from "@vue/test-utils";
import { afterEach, describe, expect, it, vi } from "vitest";
import { i18n } from "../../i18n";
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

describe("InteractSlot composer", () => {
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
});
