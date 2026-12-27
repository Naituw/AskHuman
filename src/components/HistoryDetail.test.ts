import { defineComponent, h, ref, shallowRef, type Component } from "vue";
import { flushPromises, mount, type VueWrapper } from "@vue/test-utils";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import HistoryDetail from "./HistoryDetail.vue";
import { i18n } from "../i18n";
import type { HistoryEntry } from "../lib/types";
import { attachmentsExist, fileIconDataUrl, localImagePrepare, localImageReleaseScope, openPath, readImageDataUrl } from "../lib/ipc";
import { provideHistoryPreview, useHistoryPreview, type HistoryPreview } from "../views/history/useHistoryPreview";
import { collectFindableText } from "../lib/findInDom";
import { startDrag } from "@crabnebula/tauri-plugin-drag";

const mocks = vi.hoisted(() => ({
  invoke: vi.fn(),
}));

vi.mock("@tauri-apps/api/core", () => ({
  convertFileSrc: (token: string, scheme: string) => `${scheme}://localhost/${token}`,
  invoke: mocks.invoke,
}));

vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(async () => () => {}),
}));

vi.mock("@tauri-apps/api/webviewWindow", () => ({
  getCurrentWebviewWindow: () => ({ close: vi.fn(async () => {}) }),
}));

vi.mock("@crabnebula/tauri-plugin-drag", () => ({
  startDrag: vi.fn(async () => {}),
}));
vi.mock("../lib/platform", async importOriginal => ({
  ...await importOriginal<typeof import("../lib/platform")>(), isMac: true,
}));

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

function baseEntry(over: Partial<HistoryEntry>): HistoryEntry {
  return {
    id: "entry", timestampMs: 1, project: "", source: "", channel: "popup", action: "send", isMarkdown: false,
    message: { text: "", files: [] }, questions: [], answers: [], ...over,
  };
}

// The detail lives under HistoryView, which owns the window's single preview controller.
let mounted: VueWrapper[] = [];
function mountDetail(
  entry: HistoryEntry,
  stubs: Record<string, Component> = {},
  sessionTitle = ""
) {
  const current = shallowRef(entry);
  let preview!: HistoryPreview;
  const wrapper = mount(defineComponent({
    setup() {
      preview = provideHistoryPreview(useHistoryPreview({ entry: current, blocked: ref(false), contentRef: ref(null) }));
      return () => h(HistoryDetail, { entry: current.value, sessionTitle, key: current.value.id });
    },
  }), { attachTo: document.body, global: { plugins: [i18n], stubs } });
  mounted.push(wrapper);
  return { wrapper, preview, current };
}
// `trigger` cannot set `detail`, which is how a second click of a double click is told apart.
function click(target: Element, detail = 1) {
  target.dispatchEvent(new MouseEvent("click", { bubbles: true, detail }));
}

describe("HistoryDetail", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    document.body.replaceChildren();
    i18n.global.locale.value = "en";
    vi.mocked(attachmentsExist).mockImplementation(async paths => paths.map(() => true));
    mocks.invoke.mockImplementation(async (_command: string, args: { open?: boolean; version?: number }) => ({
      revision: args.version, side: args.open ? "right" : "closed", mainWidth: 600, mainHeight: 620,
    }));
    vi.stubGlobal("requestAnimationFrame", (callback: FrameRequestCallback) => { callback(0); return 1; });
  });
  afterEach(() => { for (const wrapper of mounted) wrapper.unmount(); mounted = []; document.body.replaceChildren(); });

  it("shows the prompt and predefined options for a cancelled request", () => {
    const entry: HistoryEntry = baseEntry({
      id: "cancelled-request",
      timestampMs: 1_700_000_000_000,
      action: "cancel",
      questions: [
        {
          message: "Which release channel should we use?",
          predefinedOptions: [
            { text: "Stable", recommended: true },
            { text: "Beta", recommended: false },
          ],
        },
      ],
    });

    const { wrapper } = mountDetail(entry);

    expect(wrapper.find(".cancelled-note").exists()).toBe(false);
    expect(wrapper.find(".q-block").isVisible()).toBe(true);
    expect(wrapper.find(".plain-body").text()).toBe(
      "Which release channel should we use?"
    );
    expect(wrapper.findAll(".option").map((option) => option.text())).toEqual([
      "RecommendedStable",
      "Beta",
    ]);
    expect(wrapper.find(".rec-badge").text()).toBe("Recommended");
    expect(wrapper.find(".unanswered").text()).toBe("Not answered");
    wrapper.unmount();
  });

  describe("notes written on the Agent's text (docs/specs/message-annotations.md D23)", () => {
    const withNotes = () => baseEntry({
      id: "with-notes",
      message: { text: "The migration drops three indexes.", files: [] },
      questions: [{ message: "Go ahead?", predefinedOptions: [] }],
      answers: [{ selectedOptions: [], userInput: "Yes.", images: [], files: [] }],
      annotations: [
        { quote: "drops three indexes", note: "Which three?\nAnd why now?" },
        { quote: "migration", note: "Is it reversible?" },
      ],
    });

    it("lists them under the answer with the passage and the note", () => {
      const { wrapper } = mountDetail(withNotes());
      expect(wrapper.find(".annotations-label").text()).toBe("Annotations");
      const notes = wrapper.findAll(".annotation");
      expect(notes.map((note) => note.find(".annotation-num").text())).toEqual(["1", "2"]);
      expect(notes.map((note) => note.find(".annotation-quote").text())).toEqual(["drops three indexes", "migration"]);
      expect(notes[0].find(".reply-text").text()).toBe("Which three?\nAnd why now?");
      wrapper.unmount();
    });

    it("shows no section for an entry without notes", () => {
      const { wrapper } = mountDetail(baseEntry({ id: "plain", questions: [{ message: "Go ahead?", predefinedOptions: [] }] }));
      expect(wrapper.find(".annotations").exists()).toBe(false);
      wrapper.unmount();
    });

    it("copies them as text in the shape of the block the Agent received", async () => {
      const writeText = vi.fn(async () => {});
      vi.stubGlobal("navigator", { ...navigator, clipboard: { writeText } });
      const { wrapper } = mountDetail(withNotes());
      await wrapper.get(".copy-btn").trigger("click");
      await flushPromises();
      const text = String((writeText.mock.calls[0] as unknown[])[0]);
      expect(text).toContain("Reply:\nYes.");
      expect(text.endsWith("Annotations:\n> drops three indexes\nWhich three?\nAnd why now?\n\n> migration\nIs it reversible?")).toBe(true);
      wrapper.unmount();
      vi.unstubAllGlobals();
    });
  });

  describe("a note the Agent did not wait on (docs/specs/agent-notes.md N3)", () => {
    // How clients that do not know notes show one: an empty question with the single option "Received".
    const fallback = { questions: [{ message: "", predefinedOptions: [{ text: "Received", recommended: false }] }] };
    const received = () => baseEntry({
      id: "note-received", async: true, message: { text: "The pairing timeout is a TimeoutError.", files: [] }, ...fallback,
      answers: [{ selectedOptions: ["Received"], userInput: null, images: [], files: [] }],
    });
    const replied = () => baseEntry({
      id: "note-replied", async: true, ...fallback,
      message: { text: "Report attached.", files: [{ path: "/tmp/report.md", name: "report.md", size: 12, isImage: false }] },
      answers: [],
      noteReply: {
        delivery: "wake", text: "Please retry writes too.",
        attachments: [{ path: "/tmp/retry.log", name: "retry.log", size: 2048, isImage: false }],
        annotations: [{ quote: "TimeoutError", note: "Which timeout?" }],
      },
    });

    it("leaves drag icons cold across selections and reuses a pressed reply file's icon after remount", async () => {
      const { wrapper, current } = mountDetail(replied());
      await flushPromises();
      current.value = { ...replied(), id: "other-entry" };
      await flushPromises();
      expect(fileIconDataUrl).not.toHaveBeenCalled();
      const icon = "data:image/png;base64,reply";
      vi.mocked(fileIconDataUrl).mockResolvedValueOnce(icon);
      const chip = wrapper.get('[data-attachment-index="1"]');
      const svg = chip.get(".att-icon svg").element;
      await chip.get(".att-name").trigger("pointerdown");
      await flushPromises();
      expect(fileIconDataUrl).toHaveBeenCalledExactlyOnceWith("/tmp/retry.log");
      expect(chip.get(".att-icon svg").element).toBe(svg);
      await chip.trigger("dragstart");
      await flushPromises();
      current.value = replied();
      await flushPromises();
      await wrapper.get('[data-attachment-index="1"]').trigger("dragstart");
      await flushPromises();
      expect(fileIconDataUrl).toHaveBeenCalledOnce();
      expect(vi.mocked(startDrag).mock.calls.map(([options]) => options)).toEqual([
        { item: ["/tmp/retry.log"], icon }, { item: ["/tmp/retry.log"], icon },
      ]);
    });

    it("tags it and says it was received instead of showing the empty question", () => {
      const { wrapper } = mountDetail(received());
      expect(wrapper.get(".note-chip").text()).toBe("Note");
      expect(wrapper.get(".status-text").text()).toBe("Handled via Desktop popup");
      expect(wrapper.get(".note-received").text()).toBe("Received");
      expect(wrapper.find(".option").exists()).toBe(false);
      expect(wrapper.find(".unanswered").exists()).toBe(false);
      expect(wrapper.find(".note-route").exists()).toBe(false);
      wrapper.unmount();
    });

    it.each([
      ["en", "Away report", "Note", "Woke the Agent", "Handled via Desktop popup"],
      ["zh", "离开汇报", "留言", "唤醒", "由 桌面弹窗 处理"],
    ] as const)("marks the away report chip and preserves its reply route in %s", (locale, reportLabel, noteLabel, route, status) => {
      i18n.global.locale.value = locale;
      const { wrapper: report } = mountDetail({ ...replied(), awayReport: true });
      const { wrapper: ordinary } = mountDetail(received());
      const reportChip = report.get(".note-chip");
      expect(reportChip.text()).toBe(reportLabel);
      expect(reportChip.attributes("data-away-report")).toBe("true");
      expect(reportChip.get("svg").attributes("aria-hidden")).toBe("true");
      expect(report.get(".status-text").text()).toBe(status);
      expect(report.get(".note-route").text()).toBe(route);
      const noteChip = ordinary.get(".note-chip");
      expect(noteChip.text()).toBe(noteLabel);
      expect(noteChip.attributes("data-away-report")).toBeUndefined();
      expect(noteChip.find("svg").exists()).toBe(false);
    });

    it("keeps an ordinary entry without the tag", () => {
      const { wrapper } = mountDetail(baseEntry({ id: "plain", questions: [{ message: "Go ahead?", predefinedOptions: [] }] }));
      expect(wrapper.find(".note-chip").exists()).toBe(false);
      expect(wrapper.find(".note-outcome").exists()).toBe(false);
      expect(wrapper.get(".status-text").text()).toBe("Submitted via Desktop popup");
      wrapper.unmount();
    });

    it("shows the reply with the way it went, its files and its annotations", () => {
      const { wrapper } = mountDetail(replied());
      expect(wrapper.find(".note-received").exists()).toBe(false);
      expect(wrapper.get(".note-route").text()).toBe("Woke the Agent");
      expect(wrapper.get(".note-outcome .reply-text").text()).toBe("Please retry writes too.");
      expect(wrapper.findAll(".attachment").map(chip => chip.get(".att-name").text())).toEqual(["report.md", "retry.log"]);
      expect(wrapper.findAll(".attachment").map(chip => chip.attributes("data-attachment-index"))).toEqual(["0", "1"]);
      expect(wrapper.get(".annotation-quote").text()).toBe("TimeoutError");
      expect(wrapper.get(".annotation .reply-text").text()).toBe("Which timeout?");
      wrapper.unmount();
    });

    it("lets the preview address a reply file after the files the Agent sent", async () => {
      const { wrapper, preview } = mountDetail(replied());
      await flushPromises();
      click(wrapper.findAll(".attachment")[1].element);
      await flushPromises();
      expect(preview.attach.selectedFile.value).toBe(1);
      expect(wrapper.findAll(".attachment").map(chip => chip.classes("selected"))).toEqual([false, true]);
      wrapper.unmount();
    });

    it("copies what became of it as text", async () => {
      const writeText = vi.fn(async () => {});
      vi.stubGlobal("navigator", { ...navigator, clipboard: { writeText } });
      const { wrapper } = mountDetail(replied());
      await wrapper.get(".copy-btn").trigger("click");
      await flushPromises();
      const text = String((writeText.mock.calls[0] as unknown[])[0]);
      expect(text).toContain("Reply (Woke the Agent):\nPlease retry writes too.\nReply files:\n- /tmp/retry.log");
      expect(text.endsWith("Annotations:\n> TimeoutError\nWhich timeout?")).toBe(true);
      expect(text).not.toContain("Question");
      wrapper.unmount();
      vi.unstubAllGlobals();
    });

    it("copies a note that was only received as such", async () => {
      const writeText = vi.fn(async () => {});
      vi.stubGlobal("navigator", { ...navigator, clipboard: { writeText } });
      const { wrapper } = mountDetail(received());
      await wrapper.get(".copy-btn").trigger("click");
      await flushPromises();
      expect(String((writeText.mock.calls[0] as unknown[])[0]).endsWith("The pairing timeout is a TimeoutError.\n\nReceived")).toBe(true);
      wrapper.unmount();
      vi.unstubAllGlobals();
    });
  });

  it("routes stored Markdown prompts through the shared Mermaid component", () => {
    const entry: HistoryEntry = baseEntry({
      id: "mermaid-history",
      timestampMs: 1_700_000_000_000,
      isMarkdown: true,
      message: {
        text: "```mermaid\nsequenceDiagram\nA->>B: Hello\n```",
        files: [],
      },
    });

    const { wrapper } = mountDetail(entry, {
      MarkdownContent: {
        props: ["source"],
        template: '<div class="markdown-stub">{{ source }}</div>',
      },
    });

    expect(wrapper.get(".markdown-stub").text()).toContain("sequenceDiagram");
    wrapper.unmount();
  });

  it("uses display URLs for thumbnails; one click expands the panel, double click and Space only toggle it", async () => {
    const entry = baseEntry({
      id: "images", message: { text: "image", files: [{ path: "/tmp/a.png", name: "a.png", size: 10, isImage: true }] },
    });
    const { wrapper, preview } = mountDetail(entry);
    await flushPromises();
    expect(wrapper.get(".att-image-card img").attributes("src")).toBe("askhuman-image://localhost//tmp/a.png");
    expect(readImageDataUrl).not.toHaveBeenCalled();
    expect(localImagePrepare).toHaveBeenCalledWith("history-scope", "/tmp/a.png", undefined, undefined, true);

    const attachment = wrapper.get(".attachment");
    expect(attachment.attributes("data-attachment-index")).toBe("0");
    click(attachment.element);
    await flushPromises();
    expect(preview.attach.selectedFile.value).toBe(0);
    expect(wrapper.get(".attachment").classes()).toContain("selected");
    expect(mocks.invoke).toHaveBeenCalledWith("popup_preview_layout", expect.objectContaining({ requestId: "history:images", open: true }));

    // The second click and the dblclick of a double click change nothing and never open the system app.
    click(attachment.element, 2);
    await attachment.trigger("dblclick");
    expect(preview.attach.selectedFile.value).toBe(0);
    expect(openPath).not.toHaveBeenCalled();

    await attachment.trigger("keydown", { key: " " });
    await flushPromises();
    expect(preview.attach.selectedFile.value).toBeNull();
    expect(wrapper.get(".attachment").classes()).not.toContain("selected");
    expect(mocks.invoke).toHaveBeenLastCalledWith("popup_preview_layout", expect.objectContaining({ requestId: "history:images", open: false }));
    expect(openPath).not.toHaveBeenCalled();

    wrapper.unmount();
    await flushPromises();
    expect(localImageReleaseScope).toHaveBeenCalledWith("history-scope");
  });

  it("groups images above file pills while keeping original indexes for preview, menu and drag", async () => {
    const entry = baseEntry({
      id: "files", message: { text: "files", files: [
        { path: "/tmp/a.txt", name: "a.txt", size: 20, isImage: false },
        { path: "/tmp/a.png", name: "a.png", size: 10, isImage: true },
      ] },
    });
    const { wrapper, preview } = mountDetail(entry);
    await flushPromises();
    const attachment = wrapper.get(".att-image-cards .attachment");
    expect(wrapper.findAll(".attachment").map(item => item.attributes("data-attachment-index"))).toEqual(["1", "0"]);
    expect(wrapper.get(".att-list .att-name").text()).toBe("a.txt");
    expect(attachment.attributes("draggable")).toBe("true");
    click(attachment.element);
    await flushPromises();
    expect(preview.attach.selectedFile.value).toBe(1);
    expect(attachment.classes()).toContain("selected");
    await attachment.trigger("keydown", { key: "Enter" });
    expect(openPath).toHaveBeenCalledExactlyOnceWith("/tmp/a.png");
    await attachment.trigger("contextmenu");
    expect(mocks.invoke).toHaveBeenCalledWith("popup_preview_menu", { requestId: "history:files", index: 1 });
    await attachment.trigger("dragstart");
    const drag = vi.mocked(startDrag).mock.calls[0][0];
    expect(drag.item).toEqual(["/tmp/a.png"]);
    expect(drag.icon).toMatch(/^data:image\/png;base64,/);
    wrapper.unmount();
  });

  it("opens reply images in the panel like the popup does, while reply files still open in the system", async () => {
    const entry = baseEntry({
      id: "replies",
      questions: [{ message: "Pick", predefinedOptions: [] }],
      answers: [{ selectedOptions: [], userInput: "see attached", images: ["/tmp/x.png", "/tmp/y.png"], files: ["/tmp/notes.txt"] }],
    });
    const { wrapper, preview } = mountDetail(entry);
    await flushPromises();
    const thumbs = wrapper.findAll(".thumb-preview");
    expect(thumbs).toHaveLength(2);
    expect(thumbs[1].attributes("data-question-index")).toBe("0");
    expect(thumbs[1].attributes("data-image-index")).toBe("1");
    click(thumbs[1].element);
    await flushPromises();
    expect(preview.attach.isReplyPreview.value).toBe(true);
    expect(preview.attach.previewName.value).toBe("y.png");
    expect(wrapper.findAll(".thumb")[1].classes()).toContain("selected");
    expect(wrapper.findAll(".thumb")[0].classes()).not.toContain("selected");
    expect(mocks.invoke).toHaveBeenCalledWith("popup_preview_layout", expect.objectContaining({ requestId: "history:replies", open: true }));
    expect(openPath).not.toHaveBeenCalled();

    click(thumbs[1].element);
    await flushPromises();
    expect(preview.attach.previewOpen.value).toBe(false);

    await wrapper.get(".reply-file").trigger("click");
    expect(openPath).toHaveBeenCalledExactlyOnceWith("/tmp/notes.txt");
    wrapper.unmount();
  });

  it("follows the entry on screen: switching entries collapses the panel and the new detail starts closed", async () => {
    const first = baseEntry({ id: "one", message: { text: "", files: [{ path: "/tmp/a.md", name: "a.md", size: 1, isImage: false }] } });
    const second = baseEntry({ id: "two", message: { text: "", files: [{ path: "/tmp/b.md", name: "b.md", size: 1, isImage: false }] } });
    const { wrapper, preview, current } = mountDetail(first);
    await flushPromises();
    click(wrapper.get(".attachment").element);
    await flushPromises();
    expect(preview.attach.previewOpen.value).toBe(true);
    current.value = second;
    await flushPromises();
    expect(preview.attach.previewOpen.value).toBe(false);
    expect(preview.ownerId.value).toBe("history:two");
    expect(wrapper.get(".att-name").text()).toBe("b.md");
    expect(wrapper.get(".attachment").classes()).not.toContain("selected");
    expect(mocks.invoke).toHaveBeenCalledWith("popup_preview_prepare", expect.objectContaining({ requestId: "history:one", open: false }));
  });

  it("offers the original file when opening in the browser failed for a file the panel is not showing", async () => {
    const entry = baseEntry({ id: "browser", message: { text: "", files: [{ path: "/tmp/a.md", name: "a.md", size: 1, isImage: false }] } });
    const { wrapper, preview } = mountDetail(entry);
    await flushPromises();
    expect(wrapper.find(".attachment-browser-error").exists()).toBe(false);
    preview.attach.browserErrorIndex.value = 0;
    preview.attach.browserActionError.value = "limit";
    await flushPromises();
    const notice = wrapper.get(".attachment-browser-error");
    expect(notice.text()).toContain("a.md");
    await notice.get("button").trigger("click");
    expect(openPath).toHaveBeenCalledExactlyOnceWith("/tmp/a.md");
    wrapper.unmount();
  });

  it("marks an attachment whose file is gone, refuses to drag it and says why until another entry is shown", async () => {
    vi.mocked(attachmentsExist).mockImplementation(async paths => paths.map(path => path !== "/tmp/gone.png"));
    const entry = baseEntry({
      id: "gone", message: { text: "files", files: [
        { path: "/tmp/here.png", name: "here.png", size: 10, isImage: true },
        { path: "/tmp/gone.png", name: "gone.png", size: 2048, isImage: true },
      ] },
    });
    const { wrapper, current } = mountDetail(entry);
    await flushPromises();
    expect(attachmentsExist).toHaveBeenCalledWith(["/tmp/here.png", "/tmp/gone.png"]);
    const chips = wrapper.findAll(".attachment");
    expect(chips.map(chip => chip.classes("missing"))).toEqual([false, true]);
    expect(chips[0].get(".att-size").text()).toBe("10 B");
    expect(chips[1].get(".att-size").text()).toBe("The file no longer exists");
    expect(wrapper.find(".attachment-browser-error").exists()).toBe(false);

    await chips[1].trigger("dragstart");
    await flushPromises();
    expect(startDrag).not.toHaveBeenCalled();
    expect(wrapper.get(".attachment-browser-error").text()).toBe("gone.png — The file no longer exists");

    await chips[0].trigger("dragstart");
    await flushPromises();
    expect(startDrag).toHaveBeenCalledOnce();

    current.value = baseEntry({
      id: "next", message: { text: "", files: [{ path: "/tmp/next.md", name: "next.md", size: 1, isImage: false }] },
    });
    await flushPromises();
    expect(wrapper.find(".attachment-browser-error").exists()).toBe(false);
    expect(wrapper.get(".attachment").classes()).not.toContain("missing");
    wrapper.unmount();
  });

  it("shows inline current session title when renamed and includes both in tooltip and copy", async () => {
    const writeText = vi.fn(async () => {});
    Object.defineProperty(navigator, "clipboard", {
      value: { writeText },
      configurable: true,
    });
    const entry = baseEntry({
      id: "renamed-entry",
      agentKind: "codex",
      agentSessionId: "session-abcdef1234",
      sessionTitle: "Fix push duplicates",
      message: { text: "Check push queue", files: [] },
    });
    const { wrapper } = mountDetail(entry, {}, "Audit history titles");

    const chip = wrapper.get(".meta-session");
    expect(chip.classes()).toContain("has-current");
    expect(chip.text()).toBe("Session · Fix push duplicates (now: Audit history titles) · session-…");
    expect(chip.attributes("title")).toBe(
      "Codex · Fix push duplicates (now: Audit history titles) · session-abcdef1234"
    );

    await wrapper.get(".copy-btn").trigger("click");
    expect(writeText).toHaveBeenCalledOnce();
    const copied = (writeText.mock.calls[0] as unknown as [string])[0];
    expect(copied).toContain("Session: Fix push duplicates (now: Audit history titles) · session-abcdef1234");
    wrapper.unmount();
  });

  // The window's find reads the blocks the detail marks (src/views/history/useHistoryFind.ts): every text of the
  // record is in one of them, and the window's own words around the text are in none.
  describe("what the window's find searches", () => {
    // The Markdown renderer ends its blocks with a newline, which is not what is read.
    const found = (wrapper: VueWrapper) => wrapper.findAll("[data-find-seg]").map(block => ({
      id: block.attributes("data-find-seg"), text: collectFindableText(block.element as HTMLElement).replace(/\s+/g, " ").trim(),
    }));

    it("covers the message, its files, each question with its options and reply, and the notes written on it", () => {
      const { wrapper } = mountDetail(baseEntry({
        id: "all", isMarkdown: true,
        message: { text: "Alpha message", files: [{ path: "/tmp/alpha.md", name: "alpha.md", size: 5, isImage: false }] },
        questions: [
          { message: "First?", predefinedOptions: [{ text: "Yes", recommended: true }, { text: "No", recommended: false }] },
          { message: "Second?", predefinedOptions: [] },
        ],
        answers: [
          { selectedOptions: ["Yes"], userInput: "typed one", images: [], files: ["/tmp/reply.log"] },
          { selectedOptions: [], userInput: "typed two", images: [], files: [] },
        ],
        annotations: [{ quote: "Alpha", note: "a note" }],
      }));
      const blocks = found(wrapper);
      expect(blocks.map(block => block.id)).toEqual(["message", "files", "q-0", "q-1", "annotations"]);
      // Only what the record says: no "Question 1 of 2", "Recommended", "Reply", "Attachments", "Annotations", no
      // file sizes, check marks, file icons or note numbers.
      expect(blocks.map(block => block.text)).toEqual([
        "Alpha message", "alpha.md", "First? YesNotyped onereply.log", "Second? typed two", "Alphaa note",
      ]);
      wrapper.unmount();
    });

    it("covers what became of a note, and a cancelled ask's draft notes", () => {
      const { wrapper } = mountDetail(baseEntry({
        id: "note", async: true,
        message: { text: "Report attached.", files: [] },
        questions: [{ message: "", predefinedOptions: [{ text: "Received", recommended: false }] }],
        answers: [],
        noteReply: {
          delivery: "wake", text: "Please retry.",
          attachments: [{ path: "/tmp/retry.log", name: "retry.log", size: 2048, isImage: false }],
          annotations: [{ quote: "Report", note: "Which one?" }],
        },
      }));
      expect(found(wrapper)).toEqual([
        { id: "message", text: "Report attached." },
        { id: "note", text: "Woke the AgentPlease retry.retry.log" },
        { id: "annotations", text: "ReportWhich one?" },
      ]);
      wrapper.unmount();

      const { wrapper: cancelled } = mountDetail(baseEntry({
        id: "draft", action: "cancel",
        questions: [{ message: "Go on?", predefinedOptions: [] }],
        draft: { answers: [{ selectedOptions: [], userInput: "half typed", images: [], files: [] }], annotations: [{ quote: "Go", note: "unsent note" }] },
      }));
      expect(found(cancelled).map(block => block.id)).toEqual(["q-0", "draft-annotations"]);
      // The ask was never answered; the half-typed words are the draft's, under the question.
      expect(found(cancelled)[0]!.text).toBe("Go on?Not answeredhalf typed");
      expect(found(cancelled)[1]!.text).toBe("Gounsent note");
      cancelled.unmount();
    });
  });

  it("copies the full Agent session ID when clicking the session chip, and leaves MCP chips non-copyable", async () => {
    const writeText = vi.fn(async () => {});
    Object.defineProperty(navigator, "clipboard", { configurable: true, value: { writeText } });

    const agentEntry = baseEntry({
      id: "agent-copy",
      agentKind: "codex",
      agentSessionId: "019d3a52-7c1e-7e41-b9a8-3f6a0c2d9e10",
      sessionTitle: "Fix scrolling",
    });
    const { wrapper } = mountDetail(agentEntry);
    const chip = wrapper.get("[data-testid='history-detail-session-copy']");
    expect(chip.element.tagName).toBe("BUTTON");
    await chip.trigger("click");
    await flushPromises();
    expect(writeText).toHaveBeenCalledWith("019d3a52-7c1e-7e41-b9a8-3f6a0c2d9e10");
    expect(chip.classes()).toContain("is-copied");
    expect(wrapper.getComponent(HistoryDetail).emitted("session-id-copied")).toEqual([[true]]);
    wrapper.unmount();

    const mcpEntry = baseEntry({
      id: "mcp-only",
      project: "/work/app",
      agentKind: null,
      agentSessionId: null,
      mcpInstanceId: "mcp-instance-99",
    });
    const { wrapper: mcpWrapper } = mountDetail(mcpEntry);
    expect(mcpWrapper.find("[data-testid='history-detail-session-copy']").exists()).toBe(false);
    expect(mcpWrapper.get(".meta-session").element.tagName).toBe("SPAN");
    mcpWrapper.unmount();
  });

  it("supports drag-out, right-click menus, and missing-file refusal for reply images and reply files", async () => {
    const entry = baseEntry({
      id: "reply-ops",
      message: { text: "msg", files: [{ path: "/tmp/msg.png", name: "msg.png", size: 10, isImage: true }] },
      questions: [{ message: "Pick", predefinedOptions: [] }],
      answers: [{
        selectedOptions: [],
        userInput: "attached",
        images: ["/tmp/ok-reply.png", "/tmp/gone-reply.png"],
        files: ["/tmp/notes.md", "/tmp/gone.txt"],
      }],
    });
    vi.mocked(attachmentsExist).mockImplementation(async (paths) =>
      paths.map((p) => !p.includes("gone")),
    );
    const { wrapper } = mountDetail(entry);
    await flushPromises();

    // Agent attachment thumbnails stay non-draggable images so WKWebView drags the card cleanly.
    expect(wrapper.get(".att-image-card img").attributes("draggable")).toBe("false");

    const thumbs = wrapper.findAll(".thumbs .thumb");
    expect(thumbs[0].attributes("draggable")).toBe("true");
    expect(thumbs[0].classes()).not.toContain("missing");
    expect(thumbs[1].classes()).toContain("missing");

    const replyFiles = wrapper.findAll(".reply-files .reply-file");
    expect(replyFiles[0].attributes("draggable")).toBe("true");
    expect(replyFiles[0].classes()).not.toContain("missing");
    expect(replyFiles[1].classes()).toContain("missing");

    // Pre-warming icon + dragging an existing reply image and reply file calls startDrag.
    const icon = "data:image/png;base64,iVBORw0KGgo=";
    vi.mocked(fileIconDataUrl).mockResolvedValueOnce(icon);
    thumbs[0].element.dispatchEvent(new MouseEvent("pointerdown", { bubbles: true, button: 0 }));
    await flushPromises();
    expect(fileIconDataUrl).toHaveBeenCalledWith("/tmp/ok-reply.png");

    await thumbs[0].trigger("dragstart");
    await flushPromises();
    expect(vi.mocked(startDrag).mock.calls[0][0]).toEqual({
      item: ["/tmp/ok-reply.png"],
      icon,
    });

    await replyFiles[0].trigger("dragstart");
    await flushPromises();
    expect(vi.mocked(startDrag).mock.calls[1][0].item).toEqual(["/tmp/notes.md"]);

    // Right-clicking reply image and reply file opens owner-scoped native menus.
    await thumbs[0].trigger("contextmenu");
    expect(mocks.invoke).toHaveBeenCalledWith("popup_preview_menu", {
      requestId: "history:reply:answer:image:0::reply-ops",
      index: 0,
    });
    await replyFiles[0].trigger("contextmenu");
    expect(mocks.invoke).toHaveBeenCalledWith("popup_preview_menu", {
      requestId: "history:reply:answer:file:0::reply-ops",
      index: 0,
    });

    // Dragging a missing reply file is refused with a visible alert instead of calling startDrag.
    vi.mocked(startDrag).mockClear();
    await replyFiles[1].trigger("dragstart");
    await flushPromises();
    expect(startDrag).not.toHaveBeenCalled();
    expect(wrapper.get(".attachment-browser-error").text()).toContain("gone.txt");

    wrapper.unmount();
  });
});
