import { flushPromises, mount, type VueWrapper } from "@vue/test-utils";
import { defineComponent, h, nextTick, ref } from "vue";
import { beforeEach, describe, expect, it, vi } from "vitest";
import MarkdownContent from "./MarkdownContent.vue";
import { i18n } from "../i18n";
import {
  HTML_INLINE_DEFAULT_HEIGHT,
  HTML_PREVIEW_MAX_AUTO_BLOCKS,
  HTML_PREVIEW_MAX_BYTES,
  HTML_SANDBOX_SCHEME,
  HTML_SEAMLESS_MAX_HEIGHT,
  HTML_SEAMLESS_MIN_HEIGHT,
} from "../lib/htmlSandbox";
import { provideAttachmentPanel, type AttachmentPanelContext } from "../views/popup/attachmentPanelContext";
import type { InlineBlockPayload } from "../lib/wideBlocks";

const registeredDocs = new Map<string, string>();
let tokenSeq = 0;

vi.mock("@tauri-apps/api/core", () => ({
  convertFileSrc: (token: string, scheme: string) => `${scheme}://localhost/${token}`,
  invoke: vi.fn(async () => undefined),
}));

vi.mock("../lib/ipc", () => ({
  openPath: vi.fn(async () => {}),
  htmlSandboxRegister: vi.fn(async (html: string) => {
    const token = `tok-${++tokenSeq}`;
    registeredDocs.set(token, html);
    return token;
  }),
  htmlSandboxRelease: vi.fn(async (token: string) => {
    registeredDocs.delete(token);
  }),
  localImageCreateScope: vi.fn(async () => "scope"),
  localImagePrepare: vi.fn(async (_s: string, path: string) => ({ token: path, width: 10, height: 10 })),
  localImageReleaseScope: vi.fn(async () => {}),
}));

describe("MarkdownContent HTML preview", () => {
  beforeEach(() => {
    i18n.global.locale.value = "en";
    registeredDocs.clear();
    tokenSeq = 0;
  });

  it("renders ```html preview inline in a sandboxed iframe and toggles to source", async () => {
    const source = [
      "Here is a prototype:",
      "",
      "```html preview",
      "<button id='ok'>点我测试</button>",
      "```",
    ].join("\n");

    const wrapper = mount(MarkdownContent, {
      props: { source, enableMermaid: false },
      global: { plugins: [i18n] },
      attachTo: document.body,
    });
    await flushPromises();
    await nextTick();

    const frame = wrapper.find("iframe.html-preview-frame");
    expect(frame.exists()).toBe(true);
    expect(frame.attributes("sandbox")).toBe("allow-scripts");
    expect(frame.attributes("referrerpolicy")).toBe("no-referrer");
    const src = frame.attributes("src") ?? "";
    expect(src.startsWith(`${HTML_SANDBOX_SCHEME}://localhost/`)).toBe(true);
    const token = src.slice(`${HTML_SANDBOX_SCHEME}://localhost/`.length);
    expect(registeredDocs.get(token)).toContain("<button id='ok'>点我测试</button>");
    expect((wrapper.get("pre").element as HTMLElement).hidden).toBe(true);

    // Toggle to source view: icon stays `source` and aria-pressed tracks Source mode
    const sourceToggle = wrapper.get(".html-source-toggle");
    expect(sourceToggle.attributes("aria-pressed")).toBe("false");
    expect(sourceToggle.get("svg").attributes("data-icon")).toBe("source");
    await sourceToggle.trigger("click");
    await nextTick();
    expect(sourceToggle.attributes("aria-pressed")).toBe("true");
    expect(sourceToggle.get("svg").attributes("data-icon")).toBe("source");
    expect((wrapper.get("pre").element as HTMLElement).hidden).toBe(false);
    expect((wrapper.get(".html-preview-canvas").element as HTMLElement).hidden).toBe(true);

    wrapper.unmount();
    expect(registeredDocs.has(token)).toBe(false);
  });

  it("keeps plain ```html as code by default, toggles inline preview on Preview click, and expands in active mode", async () => {
    const activated: InlineBlockPayload[] = [];
    const panel = {
      ownerId: ref("req-1"),
      activeLinkPaths: ref(new Set<string>()),
      activeBlockId: ref<string | null>(null),
      activateBlock: (payload: InlineBlockPayload) => {
        activated.push(payload);
      },
    } as unknown as AttachmentPanelContext;

    const Host = defineComponent({
      setup() {
        provideAttachmentPanel(panel);
        return () =>
          h(MarkdownContent, {
            source: "```html\n<div>Code sample</div>\n```",
            enableMermaid: false,
          });
      },
    });

    const wrapper = mount(Host, {
      global: { plugins: [i18n] },
      attachTo: document.body,
    });
    await flushPromises();
    await nextTick();

    // No inline iframe auto-mounted for plain ```html
    expect(wrapper.find("iframe.html-preview-frame").exists()).toBe(false);
    expect((wrapper.get("pre").element as HTMLElement).hidden).toBe(false);

    // Expanding while in code mode opens kind: "code"
    await wrapper.get(".blk-expand").trigger("click");
    expect(activated).toHaveLength(1);
    expect(activated[0].kind).toBe("code");

    // Clicking the Preview button toggles inline sandboxed preview right in place; icon stays `preview`
    const previewBtn = wrapper.get(".blk-html-preview");
    expect(previewBtn.attributes("aria-pressed")).toBe("false");
    expect(previewBtn.get("svg").attributes("data-icon")).toBe("preview");
    await previewBtn.trigger("click");
    await flushPromises();
    await nextTick();
    expect(activated).toHaveLength(1);
    expect(previewBtn.attributes("aria-pressed")).toBe("true");
    expect(previewBtn.get("svg").attributes("data-icon")).toBe("preview");
    const iframe = wrapper.get("iframe.html-preview-frame");
    expect(iframe.attributes("sandbox")).toBe("allow-scripts");
    expect((wrapper.get("pre").element as HTMLElement).hidden).toBe(true);
    const token = (iframe.attributes("src") ?? "").slice(`${HTML_SANDBOX_SCHEME}://localhost/`.length);
    expect(registeredDocs.get(token)).toContain("<div>Code sample</div>");
    // A page the reader opened by hand keeps the framed card (12px inset, 520px cap); it only gains the host tokens.
    expect(registeredDocs.get(token)).toContain("padding: 12px");
    expect(registeredDocs.get(token)).not.toContain("padding: 5px");
    expect(registeredDocs.get(token)).toContain("--viz-series-1:");

    // Expanding while previewing inline opens kind: "html" in the side panel
    await wrapper.get(".blk-expand").trigger("click");
    expect(activated).toHaveLength(2);
    expect(activated[1].kind).toBe("html");
    expect(activated[1].text.trim()).toBe("<div>Code sample</div>");
    // The panel draws it as it drew the card: a page the reader opened by hand is not turned into the app's colours.
    expect(activated[1].htmlPreview).toBe("manual");

    // Clicking Preview again switches back to code view inline
    await previewBtn.trigger("click");
    await nextTick();
    expect(previewBtn.attributes("aria-pressed")).toBe("false");
    expect((wrapper.get("pre").element as HTMLElement).hidden).toBe(false);
    expect((wrapper.get(".html-preview-canvas").element as HTMLElement).hidden).toBe(true);

    wrapper.unmount();
    expect(registeredDocs.has(token)).toBe(false);
  });

  // A card is a page on paper. A frame in a transparent window gets no canvas painted by the browser, so the page tells
  // which colour its own scheme gives it and the host backs the frame with that (docs/specs/html-annotations.md H13).
  describe("the paper behind the card of a manual preview", () => {
    const openCard = async (html: string) => {
      const wrapper = mount(MarkdownContent, {
        props: { source: `\`\`\`html\n${html}\n\`\`\``, enableMermaid: false },
        global: { plugins: [i18n] },
        attachTo: document.body,
      });
      await flushPromises();
      await wrapper.get(".blk-html-preview").trigger("click");
      await flushPromises();
      await nextTick();
      return wrapper;
    };
    const frameOf = (wrapper: VueWrapper) => wrapper.get("iframe.html-preview-frame").element as HTMLIFrameElement;
    const documentOf = (wrapper: VueWrapper) => {
      const src = frameOf(wrapper).getAttribute("src") ?? "";
      return registeredDocs.get(src.slice(`${HTML_SANDBOX_SCHEME}://localhost/`.length)) ?? "";
    };
    const say = (wrapper: VueWrapper, data: unknown) => {
      window.dispatchEvent(new MessageEvent("message", { data, source: frameOf(wrapper).contentWindow }));
    };
    const canvas = (wrapper: VueWrapper, color: unknown, nonce?: string) =>
      say(wrapper, { type: "ah-html-canvas", nonce: nonce ?? /var NONCE = "([^"]+)"/.exec(documentOf(wrapper))?.[1], color });

    it("is white until the page tells its canvas, then that colour", async () => {
      const wrapper = await openCard("<p>card paper</p>");
      expect(documentOf(wrapper)).toContain("ah-html-canvas");
      expect(frameOf(wrapper).style.backgroundColor).toBe("");
      canvas(wrapper, "rgb(30, 30, 30)");
      expect(frameOf(wrapper).style.backgroundColor).toBe("rgb(30, 30, 30)");
      wrapper.unmount();
    });

    it("takes nothing from another document and nothing that is not a plain colour", async () => {
      const wrapper = await openCard("<p>card paper</p>");
      canvas(wrapper, "rgb(30, 30, 30)", "forged");
      canvas(wrapper, "url(https://example.com/x.png)");
      canvas(wrapper, "rgb(1, 2, 3); position: fixed");
      expect(frameOf(wrapper).style.backgroundColor).toBe("");
      wrapper.unmount();
    });

    it("is never painted by an auto preview, which has no paper of its own", async () => {
      const wrapper = mount(MarkdownContent, {
        props: { source: "```html preview\n<p>seamless paper</p>\n```", enableMermaid: false },
        global: { plugins: [i18n] },
        attachTo: document.body,
      });
      await flushPromises();
      await nextTick();
      expect(documentOf(wrapper)).not.toContain("ah-html-canvas");
      // Even a page that says so anyway leaves the message showing through.
      canvas(wrapper, "rgb(30, 30, 30)");
      expect(frameOf(wrapper).style.backgroundColor).toBe("");
      wrapper.unmount();
    });
  });

  describe("seamless presentation of an auto preview", () => {
    const sourceOf = (html: string) => ["Before.", "", "```html preview", html, "```", "", "After."].join("\n");

    const mountAuto = async (html: string, panel?: AttachmentPanelContext) => {
      const Host = defineComponent({
        setup() {
          if (panel) provideAttachmentPanel(panel);
          return () => h(MarkdownContent, { source: sourceOf(html), enableMermaid: false });
        },
      });
      const wrapper = mount(Host, { global: { plugins: [i18n] }, attachTo: document.body });
      await flushPromises();
      await nextTick();
      return wrapper;
    };
    const documentOf = (wrapper: VueWrapper) => {
      const src = wrapper.get("iframe.html-preview-frame").attributes("src") ?? "";
      return registeredDocs.get(src.slice(`${HTML_SANDBOX_SCHEME}://localhost/`.length)) ?? "";
    };
    /** What the page's bridge reports from inside the frame. */
    const reportHeight = (wrapper: VueWrapper, height: number) => {
      const nonce = /var NONCE = "([^"]+)"/.exec(documentOf(wrapper))?.[1] ?? "";
      const frame = wrapper.get("iframe.html-preview-frame").element as HTMLIFrameElement;
      window.dispatchEvent(new MessageEvent("message", {
        data: { type: "ah-html-height", nonce, height },
        source: frame.contentWindow,
      }));
    };
    const heightOf = (wrapper: VueWrapper) =>
      (wrapper.get("iframe.html-preview-frame").element as HTMLIFrameElement).style.height;

    it("has a quiet bar over the page, caption left and actions right, and the page carries the host's tokens", async () => {
      const wrapper = await mountAuto("<p>seamless structure</p>");
      const block = wrapper.get(".html-preview-block");
      expect(block.classes()).toEqual(expect.arrayContaining(["html-preview-rendered", "is-seamless"]));
      // `has-bar` is what turns a code block or a table into a card with a header; the page stays without that chrome.
      expect(block.classes()).not.toContain("has-bar");
      expect(block.find(".html-preview-actions").exists()).toBe(false);

      const bar = block.get(".blk-bar");
      expect(block.element.firstElementChild).toBe(bar.element);
      expect(bar.attributes("data-find-skip")).toBe("");
      expect(bar.get(".blk-caption").text()).toBe("HTML preview");
      expect(bar.element.firstElementChild).toBe(bar.get(".blk-caption").element);
      const actions = bar.get(".blk-actions");
      expect(bar.element.lastElementChild).toBe(actions.element);
      expect(actions.attributes("role")).toBe("toolbar");
      expect(actions.attributes("aria-label")).toBe("HTML preview");
      expect(actions.find(".html-source-toggle").exists()).toBe(true);
      expect(actions.find(".blk-copy").exists()).toBe(true);

      const doc = documentOf(wrapper);
      expect(doc).toContain(":where(body) { display: flow-root; margin: 0; padding: 5px; }");
      expect(doc).toContain("--viz-series-1:");
      expect(doc).toContain("--foreground:");
      expect(doc).toContain("--ah-bg:");
      wrapper.unmount();
    });

    it("fills --background with what the surroundings paint behind the page, so a page that paints itself blends into a note", async () => {
      // An opaque paper under a translucent note card: the page sits on their blend, not on the window colour.
      const paper = document.createElement("div");
      paper.style.backgroundColor = "rgb(26, 27, 31)";
      const note = document.createElement("div");
      note.style.backgroundColor = "rgba(76, 195, 217, 0.1)";
      paper.append(note);
      document.body.append(paper);
      const Host = defineComponent({
        setup: () => () => h(MarkdownContent, { source: sourceOf("<p>on a note</p>"), enableMermaid: false }),
      });
      const wrapper = mount(Host, { global: { plugins: [i18n] }, attachTo: note });
      await flushPromises();
      await nextTick();
      const doc = documentOf(wrapper);
      expect(doc).toContain("--background: rgb(31 44 50);");
      expect(doc).toContain("--popover: rgb(31 44 50);");
      wrapper.unmount();
      paper.remove();
    });

    it("shows source in the code-block look and returns to the bare page", async () => {
      const wrapper = await mountAuto("<p>seamless source</p>");
      const block = wrapper.get(".html-preview-block");
      expect(block.classes()).not.toContain("is-showing-source");
      await wrapper.get(".html-source-toggle").trigger("click");
      expect(block.classes()).toContain("is-showing-source");
      expect((wrapper.get("pre").element as HTMLElement).hidden).toBe(false);
      await wrapper.get(".html-source-toggle").trigger("click");
      expect(block.classes()).not.toContain("is-showing-source");
      expect((wrapper.get("pre").element as HTMLElement).hidden).toBe(true);
      wrapper.unmount();
    });

    it("grows with the page up to the cap, and starts a returning page at the height it last had", async () => {
      const html = "<p>seamless height</p>";
      const first = await mountAuto(html);
      expect(heightOf(first)).toBe(`${HTML_INLINE_DEFAULT_HEIGHT}px`);
      reportHeight(first, 700);
      expect(heightOf(first)).toBe("700px");
      reportHeight(first, HTML_SEAMLESS_MAX_HEIGHT + 900);
      expect(heightOf(first)).toBe(`${HTML_SEAMLESS_MAX_HEIGHT}px`);
      reportHeight(first, 3);
      expect(heightOf(first)).toBe(`${HTML_SEAMLESS_MIN_HEIGHT}px`);
      reportHeight(first, 640);
      first.unmount();

      // The same page again (a re-render, the history window) does not jump from the default to its real height.
      const again = await mountAuto(html);
      expect(heightOf(again)).toBe("640px");
      again.unmount();
    });

    it("is expanded as an automatic preview, so the panel keeps the look it has in the message", async () => {
      const activated: InlineBlockPayload[] = [];
      const panel = {
        ownerId: ref("req-1"),
        activeLinkPaths: ref(new Set<string>()),
        activeBlockId: ref<string | null>(null),
        activateBlock: (payload: InlineBlockPayload) => { activated.push(payload); },
        attachmentAnnotations: undefined,
      } as unknown as AttachmentPanelContext;
      const wrapper = await mountAuto("<p>seamless expand</p>", panel);
      await wrapper.get(".blk-expand").trigger("click");
      expect(activated).toHaveLength(1);
      expect(activated[0]).toMatchObject({ kind: "html", htmlPreview: "auto", blockIndex: 0 });
      expect(activated[0].text.trim()).toBe("<p>seamless expand</p>");
      wrapper.unmount();
    });

    it("shows the annotation count on the annotate button of the bar", async () => {
      const count = ref(2);
      const annotations = {
        readonly: true,
        enabled: ref(false),
        activeHtmlTool: ref("browse"),
        countForInlineHtml: () => count.value,
      };
      const panel = {
        ownerId: ref("req-1"),
        activeLinkPaths: ref(new Set<string>()),
        activeBlockId: ref<string | null>(null),
        activateBlock: () => {},
        attachmentAnnotations: annotations,
      } as unknown as AttachmentPanelContext;
      const wrapper = await mountAuto("<p>seamless count</p>", panel);
      const block = wrapper.get(".html-preview-block");
      const annotate = block.get(".blk-bar .blk-actions .html-annotate-btn");
      expect(annotate.get(".blk-btn-badge").text()).toBe("2");
      expect(annotate.attributes("aria-label")).toBe("Annotate (2)");
      expect((annotate.element as HTMLButtonElement).hidden).toBe(false);
      count.value = 5;
      await nextTick();
      expect(annotate.get(".blk-btn-badge").text()).toBe("5");
      expect(annotate.attributes("aria-label")).toBe("Annotate (5)");
      // A read-only block without notes has nothing to annotate, so the button goes.
      count.value = 0;
      await nextTick();
      expect(annotate.find(".blk-btn-badge").exists()).toBe(false);
      expect((annotate.element as HTMLButtonElement).hidden).toBe(true);
      wrapper.unmount();
    });
  });

  it("enforces the auto-preview count limit and 256 KB size limit", async () => {
    const blocks = Array.from(
      { length: HTML_PREVIEW_MAX_AUTO_BLOCKS + 1 },
      (_, i) => `\`\`\`html preview\n<div>Block ${i}</div>\n\`\`\``,
    ).join("\n\n");

    const wrapper = mount(MarkdownContent, {
      props: { source: blocks, enableMermaid: false },
      global: { plugins: [i18n] },
      attachTo: document.body,
    });
    await flushPromises();
    await nextTick();

    expect(wrapper.findAll("iframe.html-preview-frame")).toHaveLength(HTML_PREVIEW_MAX_AUTO_BLOCKS);
    expect(wrapper.get(".html-preview-status").text()).toContain("Auto-preview limit reached");
    wrapper.unmount();

    const oversized = `\`\`\`html preview\n${"a".repeat(HTML_PREVIEW_MAX_BYTES + 10)}\n\`\`\``;
    const big = mount(MarkdownContent, {
      props: { source: oversized, enableMermaid: false },
      global: { plugins: [i18n] },
      attachTo: document.body,
    });
    await flushPromises();
    await nextTick();
    expect(big.find("iframe.html-preview-frame").exists()).toBe(false);
    expect(big.get(".html-preview-status").text()).toContain("256 KB");
    big.unmount();
  });
});
