import { enableAutoUnmount, flushPromises, mount } from "@vue/test-utils";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { i18n } from "../i18n";
import { applyTheme } from "../lib/theme";
import MarkdownIt from "markdown-it";
import { ensureCodeHighlightReady, markdownReady } from "../lib/markdown";
import inlineSpacing from "../../ios/Fixtures/wire-v1/inline_spacing.json";
import notes from "../../ios/Fixtures/wire-v1/markdown-notes.json";
import AttachmentMarkdownContent from "./AttachmentMarkdownContent.vue";

const render = vi.hoisted(() => vi.fn());
const loadMermaidAdapter = vi.hoisted(() => vi.fn(async () => ({ renderMermaid: render })));
const prepare = vi.hoisted(() => vi.fn());
vi.mock("../lib/ipc", async importOriginal => ({
  ...await importOriginal<typeof import("../lib/ipc")>(),
  localImageCreateScope: async () => "scope",
  localImagePrepare: prepare,
  localImageReleaseScope: async () => {},
}));
vi.mock("@tauri-apps/api/core", () => ({
  convertFileSrc: (token: string) => "askhuman-image://localhost/" + token,
}));
vi.mock("../lib/mermaidLoader", () => ({ loadMermaidAdapter }));
const html = '<p>Body</p><a href="">Blocked</a><div class="mermaid-block" data-mermaid-pending><pre><code class="language-mermaid">flowchart TD\nA--&gt;B\n</code></pre></div>';
enableAutoUnmount(afterEach);

describe("attachment Markdown content", () => {
  it("reads only the selected local image and falls back to the img in the same project", async () => {
    prepare.mockReset().mockResolvedValue({ token: "day", width: 320, height: 180 });
    const wrapper = mount(AttachmentMarkdownContent, { global: { plugins: [i18n] }, props: {
      html: '<picture><img data-md-dark="night.webp" data-md-image="day.webp" alt="Window"></picture>',
    } });
    await flushPromises();
    expect(prepare).not.toHaveBeenCalled();
    await wrapper.setProps({ documentImages: { directory: "/p/docs", project: "/p", requestId: "request" } });
    await flushPromises();
    expect(prepare).toHaveBeenCalledWith("scope", "/p/docs/day.webp", "request", "/p");
    prepare.mockRejectedValueOnce("readFailed");
    applyTheme("dark");
    await flushPromises();
    expect(prepare.mock.calls.map(call => call[1])).toEqual(["/p/docs/day.webp", "/p/docs/night.webp", "/p/docs/day.webp"]);
    expect(wrapper.get("img").attributes("data-local-image")).toBe("/p/docs/day.webp");
  });
  beforeEach(() => {
    applyTheme("light");
    i18n.global.locale.value = "en";
    render.mockReset().mockResolvedValue({ documentUrl: "data:text/html;charset=UTF-8;base64,PGh0bWw+PC9odG1sPg==", width: 300, height: 180, findText: "A B", accTitle: "Flow", accDescription: "" });
    loadMermaidAdapter.mockReset().mockImplementation(async () => ({ renderMermaid: render }));
  });
  it("renders backend-marked diagrams and redraws for appearance without changing the URL policy", async () => {
    const wrapper = mount(AttachmentMarkdownContent, { props: { html }, global: { plugins: [i18n] }, attachTo: document.body });
    await vi.waitFor(() => expect(wrapper.find("iframe").exists()).toBe(true));
    expect(render).toHaveBeenLastCalledWith("flowchart TD\nA-->B\n", "light", 14);
    expect(wrapper.get("a").attributes("href")).toBe("");
    const bar = wrapper.get(".mermaid-block > .blk-bar");
    expect(bar.findAll("button")).toHaveLength(2);
    expect(bar.find(".blk-expand").exists()).toBe(false);
    const toggle = bar.get(".mermaid-source-toggle");
    expect(toggle.attributes("aria-pressed")).toBe("false");
    await toggle.trigger("click");
    expect(toggle.attributes("aria-pressed")).toBe("true");
    expect(wrapper.get("pre").attributes("hidden")).toBeUndefined();
    expect(wrapper.get(".mermaid-canvas").attributes("hidden")).toBeDefined();
    await toggle.trigger("click");
    expect(wrapper.get(".mermaid-block").attributes("data-find-atomic")).toBeDefined();
    applyTheme("dark");
    await vi.waitFor(() => expect(render).toHaveBeenCalledTimes(2));
    await flushPromises();
    expect(render).toHaveBeenLastCalledWith("flowchart TD\nA-->B\n", "dark", 14);
    expect(wrapper.findAll("iframe")).toHaveLength(1);
    await wrapper.setProps({ html: '<pre><code class="language-less">flowchart TD</code></pre>' });
    await flushPromises();
    expect(wrapper.findAll("iframe")).toHaveLength(0);
    expect(render).toHaveBeenCalledTimes(2);
  });

  it("skips rendering inline Mermaid blocks if disposed before the adapter finishes loading", async () => {
    await markdownReady;
    let resolveAdapter!: (adapter: { renderMermaid: typeof render }) => void;
    loadMermaidAdapter.mockImplementationOnce(
      () => new Promise((resolve) => { resolveAdapter = resolve; }),
    );
    const wrapper = mount(AttachmentMarkdownContent, { props: { html }, global: { plugins: [i18n] }, attachTo: document.body });
    await flushPromises();
    expect(loadMermaidAdapter).toHaveBeenCalledTimes(1);
    wrapper.unmount();
    resolveAdapter({ renderMermaid: render });
    await flushPromises();
    expect(render).not.toHaveBeenCalled();
  });

  const plain = new MarkdownIt({ breaks: true });
  it.each(inlineSpacing)("matches message spacing for $source", async ({ source, text, gaps }) => {
    await markdownReady;
    const wrapper = mount(AttachmentMarkdownContent, { props: { html: plain.render(source) }, global: { plugins: [i18n] } });
    await flushPromises();
    expect(wrapper.element.textContent?.trim()).toBe(text);
    expect(wrapper.findAll("a,code").map(({ element }) => {
      const start = element.hasAttribute("data-md-before"), end = element.hasAttribute("data-md-after");
      return start && end ? "both" : start ? "start" : end ? "end" : "none";
    })).toEqual(gaps);
  });

  it("recognizes bare URLs but preserves code, authored links and blocked destinations", async () => {
    await markdownReady;
    const html = plain.render(notes.breaks) + '<a href="">https://example.org/blocked</a>' +
      '<p>file:///tmp/test ftp://example.org/foo</p><pre><code>https://example.org/code</code></pre>';
    const wrapper = mount(AttachmentMarkdownContent, { props: { html }, global: { plugins: [i18n] } });
    await flushPromises();
    expect(wrapper.findAll("a").map(a => a.attributes("href"))).toEqual(["https://example.org/report", ""]);
    expect(wrapper.find("code a, a a, [data-local-file], [data-local-link]").exists()).toBe(false);
  });

  it("decorates only resolved local labels and keeps file activation with the panel", async () => {
    await markdownReady;
    const html = '<p>见<a href="" data-local-link="guide.md"><code>guide.md</code></a>说明。</p>';
    for (const path of ["/project/guide.md", null]) {
      const wrapper = mount(AttachmentMarkdownContent, { props: { html, localLinkPath: () => path }, global: { plugins: [i18n] } });
      await flushPromises();
      expect(wrapper.get("a").attributes("data-md-file")).toBe(path ? "md" : undefined);
      expect(wrapper.find("[data-md-file-label]").exists()).toBe(!!path);
      expect(wrapper.find("[data-local-file]").exists()).toBe(false);
      expect(wrapper.get("a").attributes("href")).toBe("");
    }
  });

  it("syntax-highlights pre-rendered attachment code blocks while leaving unlabeled blocks plain", async () => {
    await markdownReady;
    const html =
      '<pre><code class="language-rust">pub fn add(a: i32, b: i32) -&gt; i32 { a + b }\n</code></pre>' +
      '<pre><code>plain output\n</code></pre>';
    const wrapper = mount(AttachmentMarkdownContent, { props: { html }, global: { plugins: [i18n] } });
    await flushPromises();
    await ensureCodeHighlightReady();
    await flushPromises();
    const blocks = wrapper.findAll(".code-block");
    expect(blocks).toHaveLength(2);
    expect(blocks[0].findAll(".ah-hl").length).toBeGreaterThan(0);
    expect(blocks[0].get("code").element.textContent).toBe("pub fn add(a: i32, b: i32) -> i32 { a + b }\n");
    expect(blocks[1].findAll(".ah-hl")).toHaveLength(0);
    expect(blocks[1].get("code").element.textContent).toBe("plain output\n");
  });
});
