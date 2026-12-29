// A request another Mac asked that this Mac only received (Mac Multiplex), in the history detail: where it came from,
// how it ended in words, what stands where a reply this Mac never got would be, and that nothing in it reaches for a
// directory of this Mac.
import { defineComponent, h, ref, shallowRef } from "vue";
import { flushPromises, mount, type VueWrapper } from "@vue/test-utils";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import HistoryDetail from "./HistoryDetail.vue";
import { i18n } from "../i18n";
import type { HistoryEntry, RemoteHistory } from "../lib/types";
import MarkdownContent from "./MarkdownContent.vue";
import { normalizeInlineHref } from "../lib/inlineRef";
import { provideAttachmentPanel } from "../views/popup/attachmentPanelContext";
import { startDrag } from "@crabnebula/tauri-plugin-drag";
import { attachmentsExist, localImagePrepare, openPath } from "../lib/ipc";
import { provideHistoryPreview, useHistoryPreview } from "../views/history/useHistoryPreview";

const mocks = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({
  convertFileSrc: (token: string, scheme: string) => `${scheme}://localhost/${token}`,
  invoke: mocks.invoke,
}));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn(async () => () => {}) }));
vi.mock("@tauri-apps/api/webviewWindow", () => ({ getCurrentWebviewWindow: () => ({ close: vi.fn(async () => {}) }) }));
vi.mock("@crabnebula/tauri-plugin-drag", () => ({ startDrag: vi.fn(async () => {}) }));
vi.mock("../lib/ipc", () => ({
  fileIconDataUrl: vi.fn(async () => ""),
  attachmentsExist: vi.fn(async (paths: string[]) => paths.map(() => true)),
  openPath: vi.fn(async () => {}),
  readImageDataUrl: vi.fn(async () => ""),
  localImageCreateScope: vi.fn(async () => "history-scope"),
  localImagePrepare: vi.fn(async (_scope: string, path: string) => ({ token: path, width: 10, height: 10 })),
  localImageReleaseAsset: vi.fn(async () => {}),
  localImageReleaseScope: vi.fn(async () => {}),
  showAttachmentMenu: vi.fn(async () => {}),
}));

const QUESTIONS = [
  { message: "Which one should I take?", predefinedOptions: [{ text: "Yes", recommended: false }, { text: "No", recommended: false }] },
  { message: "Anything else?", predefinedOptions: [] },
];

function remoteEntry(remote: Partial<RemoteHistory>, over: Partial<HistoryEntry> = {}): HistoryEntry {
  const answered = (remote.outcome ?? "answered") === "answered";
  return {
    id: "mac:studio:r1", timestampMs: 1_700_000_000_000, project: "mac:studio:/Users/me/app", source: "Claude Code",
    agentKind: "claude", agentSessionId: "s-1", channel: answered ? "popup" : "remote", action: answered ? "send" : "cancel",
    isMarkdown: false, message: { text: "Review the plan", files: [] }, questions: QUESTIONS,
    answers: answered
      ? [{ selectedOptions: ["Yes"], userInput: "go ahead", images: [], files: [] }, { selectedOptions: [], userInput: "", images: [], files: [] }]
      : [],
    remote: { hostId: "studio", hostName: "Mac Studio", outcome: "answered", by: null, ...remote },
    ...over,
  };
}

let mounted: VueWrapper[] = [];
function mountDetail(entry: HistoryEntry) {
  const wrapper = mount(defineComponent({
    setup() {
      const preview = provideHistoryPreview(useHistoryPreview({ entry: shallowRef(entry), blocked: ref(false), contentRef: ref(null) }));
      provideAttachmentPanel(preview.panel);
      return () => h(HistoryDetail, { entry, key: entry.id });
    },
  }), { attachTo: document.body, global: { plugins: [i18n] } });
  mounted.push(wrapper);
  return wrapper;
}

describe("a request another Mac asked, in the history detail", () => {
  let copied: string[];
  beforeEach(() => {
    vi.clearAllMocks();
    document.body.replaceChildren();
    i18n.global.locale.value = "en";
    copied = [];
    Object.defineProperty(navigator, "clipboard", { configurable: true, value: { writeText: vi.fn(async (text: string) => { copied.push(text); }) } });
    mocks.invoke.mockImplementation(async (_command: string, args: { open?: boolean; version?: number }) => ({
      revision: args.version, side: args.open ? "right" : "closed", mainWidth: 600, mainHeight: 620,
    }));
    vi.stubGlobal("requestAnimationFrame", (callback: FrameRequestCallback) => { callback(0); return 1; });
  });
  afterEach(() => { for (const wrapper of mounted) wrapper.unmount(); mounted = []; document.body.replaceChildren(); });

  it("uses the origin inline assets in both the message and question Markdown", async () => {
    const paths = ["shots/ui.png", "/tmp/ui.png"];
    const wrapper = mountDetail(remoteEntry({
      inlineAssets: [{
        refKeys: paths.map(path => normalizeInlineHref(path)!.refKey),
        status: "file",
        asset: { assetId: "in:0", name: "ui.png", size: 1024, mime: "image/png", isImage: true, thumb: "_9j_2Q" },
      }],
    }, {
      isMarkdown: true,
      message: { text: "![message](shots/ui.png)", files: [] },
      questions: [{ message: "![question](/tmp/ui.png)", predefinedOptions: [] }],
    }));
    await flushPromises();
    expect(wrapper.findAllComponents(MarkdownContent).map(md => md.props("remote"))).toEqual([true, true]);
    expect(wrapper.findAll("img").map(img => img.attributes("src"))).toEqual(Array(2).fill("data:image/jpeg;base64,/9j/2Q=="));
    expect(localImagePrepare).not.toHaveBeenCalled();
    expect(attachmentsExist).not.toHaveBeenCalled();
  });

  it("renders saved JPEGs and placeholders without treating asset IDs as local paths", async () => {
    const wrapper = mountDetail(remoteEntry({ attachmentThumbs: { "asset:1": "_9j_2Q" } }, {
      message: { text: "Files", files: [
        { path: "remote:studio:asset:0", name: "notes.txt", isImage: false, size: 2048 },
        { path: "remote:studio:asset:1", name: "chart.png", isImage: true, size: 1024 },
        { path: "remote:studio:asset:2", name: "photo.png", isImage: true, size: 4096 },
      ] },
    }));
    await flushPromises();
    const cards = wrapper.findAll(".att-image-cards .att-image-card");
    expect(cards[0].get("img").attributes("src")).toBe("data:image/jpeg;base64,/9j/2Q==");
    expect(cards[1].find(".att-image-thumb svg").exists()).toBe(true);
    expect(wrapper.get(".att-list .att-size").text()).toBe("2.0 KB");
    expect(wrapper.find(".missing").exists()).toBe(false);
    expect(wrapper.text()).not.toContain("The file no longer exists");
    for (const item of wrapper.findAll(".attachment")) {
      expect(item.attributes("title")).toBe(item.get(".att-name").text());
      expect(item.attributes("draggable")).toBe("false");
      await item.trigger("pointerdown");
      await item.trigger("click");
      await item.trigger("keydown", { key: "Enter" });
      await item.trigger("dragstart");
      await item.trigger("contextmenu");
    }
    expect(startDrag).not.toHaveBeenCalled();
    expect(openPath).not.toHaveBeenCalled();
    expect(localImagePrepare).not.toHaveBeenCalled();
    expect(attachmentsExist).not.toHaveBeenCalled();
    expect(mocks.invoke.mock.calls.map(([cmd]) => cmd)).not.toContain("popup_preview_thumbnail");
    expect(mocks.invoke.mock.calls.map(([cmd]) => cmd)).not.toContain("popup_preview_menu");
  });

  it("names the Mac that asked it", () => {
    const wrapper = mountDetail(remoteEntry({}));
    const chip = wrapper.get(".meta-host");
    expect(chip.text()).toBe("From Mac Studio");
    expect(chip.attributes("title")).toBe("Asked on Mac Studio");
  });

  it("reads an answer this Mac sent like any reply, with the choices it made", () => {
    const wrapper = mountDetail(remoteEntry({}));
    expect(wrapper.get(".status-text").text()).toBe("Submitted via Desktop popup");
    expect(wrapper.get(".status-banner").classes()).not.toContain("cancel");
    expect(wrapper.get(".status-banner").classes()).not.toContain("elsewhere");
    expect(wrapper.findAll(".q-block")[0].findAll(".option.selected").map((option) => option.text())).toEqual(["✓Yes"]);
    expect(wrapper.get(".reply-text").text()).toBe("go ahead");
  });

  it("says who answered a request another device won, and that this Mac has no copy of the reply", () => {
    const named = mountDetail(remoteEntry({ outcome: "answeredElsewhere", by: "iPhone 15" }));
    expect(named.get(".status-text").text()).toBe("Answered on iPhone 15");
    // Neither a cancellation nor one of this Mac's own replies.
    expect(named.get(".status-banner").classes()).toContain("elsewhere");
    expect(named.get(".status-banner").classes()).not.toContain("cancel");
    expect(named.findAll(".unanswered").map((line) => line.text())).toEqual([
      "The reply was sent from another device. This device keeps no copy of it.",
      "The reply was sent from another device. This device keeps no copy of it.",
    ]);
    // The question and its options are all there, none of them marked as chosen.
    expect(named.findAll(".q-block")[0].findAll(".option")).toHaveLength(2);
    expect(named.findAll(".option.selected")).toHaveLength(0);

    const unnamed = mountDetail(remoteEntry({ outcome: "answeredElsewhere" }, { id: "mac:studio:r2" }));
    expect(unnamed.get(".status-text").text()).toBe("Answered on another device");
  });

  it.each([
    ["cancelled", "Cancelled"],
    ["expired", "Timed out"],
    ["ended", "Ended; how is unknown"],
  ] as const)("tells a request that %s apart, as a cancellation without a reply", (outcome, status) => {
    const wrapper = mountDetail(remoteEntry({ outcome }));
    expect(wrapper.get(".status-text").text()).toBe(status);
    expect(wrapper.get(".status-banner").classes()).toContain("cancel");
    expect(wrapper.findAll(".unanswered").map((line) => line.text())).toEqual(["Not answered", "Not answered"]);
  });

  it("says it in Chinese too", async () => {
    i18n.global.locale.value = "zh";
    const wrapper = mountDetail(remoteEntry({ outcome: "answeredElsewhere", by: "iPhone 15" }));
    expect(wrapper.get(".meta-host").text()).toBe("来自 Mac Studio");
    expect(wrapper.get(".status-text").text()).toBe("已在 iPhone 15 上回答");
    expect(wrapper.get(".unanswered").text()).toBe("回复来自其他设备，本机没有留存副本。");
  });

  it("shows the project but never opens it: its directory is on the other Mac", async () => {
    const wrapper = mountDetail(remoteEntry({}));
    const chip = wrapper.get(".meta-workspace");
    expect(chip.text()).toBe("app");
    expect((chip.element as HTMLButtonElement).disabled).toBe(true);
    expect(chip.find(".meta-arrow").exists()).toBe(false);
    expect(chip.attributes("title")).toBeUndefined();
    await chip.trigger("click");
    expect(openPath).not.toHaveBeenCalled();
  });

  it("leaves the entries of this Mac alone", async () => {
    const local = remoteEntry({}, { id: "own", project: "/Users/me/app", channel: "popup", action: "send", remote: null });
    const wrapper = mountDetail(local);
    expect(wrapper.find(".meta-host").exists()).toBe(false);
    const chip = wrapper.get(".meta-workspace");
    expect((chip.element as HTMLButtonElement).disabled).toBe(false);
    expect(chip.attributes("title")).toBe("/Users/me/app");
    expect(chip.find(".meta-arrow").exists()).toBe(true);
    await chip.trigger("click");
    expect(openPath).toHaveBeenCalledExactlyOnceWith("/Users/me/app");
  });

  it("copies it with the Mac it came from and without a directory that means nothing here", async () => {
    const wrapper = mountDetail(remoteEntry({ outcome: "answeredElsewhere", by: "iPhone 15" }));
    await wrapper.get(".status-banner .copy-btn").trigger("click");
    await flushPromises();
    const text = copied[0];
    expect(text).toContain("Answered on iPhone 15");
    expect(text).toContain("From Mac Studio");
    expect(text).not.toContain("mac:studio");
    expect(text).toContain("The reply was sent from another device. This device keeps no copy of it.");
  });

  it("renders a remote note settled elsewhere without fabricating a local Received pill", async () => {
    const note = remoteEntry(
      { outcome: "answeredElsewhere", by: "iPhone 15" },
      {
        id: "mac:studio:note-1",
        async: true,
        message: { text: "Build finished cleanly", files: [] },
        questions: [{ message: "", predefinedOptions: [{ text: "Received", recommended: false }] }],
        answers: [],
      },
    );
    const wrapper = mountDetail(note);
    expect(wrapper.get(".status-banner").classes()).toContain("elsewhere");
    expect(wrapper.get(".status-banner").classes()).not.toContain("cancel");
    expect(wrapper.get(".status-text").text()).toBe("Answered on iPhone 15");
    expect(wrapper.get(".meta-host").text()).toBe("From Mac Studio");
    expect(wrapper.get(".note-chip").text()).toBe("Note");
    expect(wrapper.text()).toContain("Build finished cleanly");
    expect(wrapper.find("[data-note-outcome]").exists()).toBe(false);
    expect(wrapper.find(".note-received").exists()).toBe(false);

    await wrapper.get(".status-banner .copy-btn").trigger("click");
    await flushPromises();
    expect(copied[0]).toContain("Answered on iPhone 15");
    expect(copied[0]).toContain("From Mac Studio");
    expect(copied[0]).toContain("Build finished cleanly");
    expect(copied[0]).not.toContain("Received");

    // A remote note handled on this Mac still shows its Received pill.
    const localHandled = mountDetail(remoteEntry(
      { outcome: "answered", by: null },
      {
        id: "mac:studio:note-2",
        async: true,
        message: { text: "Deploy ready", files: [] },
        questions: [{ message: "", predefinedOptions: [{ text: "Received", recommended: false }] }],
        answers: [{ selectedOptions: ["Received"], userInput: null, images: [], files: [] }],
      },
    ));
    expect(localHandled.get(".status-text").text()).toBe("Handled via Desktop popup");
    expect(localHandled.get(".note-received").text()).toBe("Received");
  });
});
