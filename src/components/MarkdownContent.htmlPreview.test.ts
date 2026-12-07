import { flushPromises, mount } from "@vue/test-utils";
import { defineComponent, h, nextTick, ref } from "vue";
import { beforeEach, describe, expect, it, vi } from "vitest";
import MarkdownContent from "./MarkdownContent.vue";
import { i18n } from "../i18n";
import {
  HTML_PREVIEW_MAX_AUTO_BLOCKS,
  HTML_PREVIEW_MAX_BYTES,
  HTML_SANDBOX_SCHEME,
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

    // Expanding while previewing inline opens kind: "html" in the side panel
    await wrapper.get(".blk-expand").trigger("click");
    expect(activated).toHaveLength(2);
    expect(activated[1].kind).toBe("html");
    expect(activated[1].text.trim()).toBe("<div>Code sample</div>");

    // Clicking Preview again switches back to code view inline
    await previewBtn.trigger("click");
    await nextTick();
    expect(previewBtn.attributes("aria-pressed")).toBe("false");
    expect((wrapper.get("pre").element as HTMLElement).hidden).toBe(false);
    expect((wrapper.get(".html-preview-canvas").element as HTMLElement).hidden).toBe(true);

    wrapper.unmount();
    expect(registeredDocs.has(token)).toBe(false);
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
