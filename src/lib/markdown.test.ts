import { beforeAll, describe, expect, it, vi } from "vitest";
import { normalizeInlineHref } from "./inlineRef";
import {
  attachCodeHighlightUpgrade, codeHighlightReady, createSourceHighlighter, ensureCodeHighlightReady,
  handleCodeCopyClick, languageForFilename, markdownReady, renderMarkdown,
} from "./markdown";
import { todoLink } from "./todoRefs";
import inlineSpacing from "../../ios/Fixtures/wire-v1/inline_spacing.json";
import notes from "../../ios/Fixtures/wire-v1/markdown-notes.json";

// The renderer is loaded lazily (R4 bundle split); tests exercise the real one.
beforeAll(() => markdownReady);

it("exposes lazy source highlighting and publishes readiness for reactive consumers", async () => {
  expect(codeHighlightReady.value).toBe(false);
  expect(languageForFilename("README.txt")).toBeNull();
  expect(createSourceHighlighter("const x = 42;", "example.ts", { isFilename: true })).toBeNull();
  expect(languageForFilename("App.kt")).toBeNull();
  expect(await ensureCodeHighlightReady()).toBe(true);
  expect(codeHighlightReady.value).toBe(true);
  expect(languageForFilename("App.kt")).toBe("kotlin");
  expect(languageForFilename("README.txt")).toBeNull();
  const h = createSourceHighlighter("const x = 42;", "example.ts", { isFilename: true });
  expect(h?.getLineTokens(0)?.[0].style).toContain("--hl-l:");
  h?.dispose();
});

describe("notes and tasks shared with file previews", () => {
  function render(source: string) {
    const root = document.createElement("div");
    root.innerHTML = renderMarkdown(source, { localImages: true, baseDirectory: "/project" });
    return root;
  }
  it("keeps the definition visible and never opens it as a file", () => {
    const root = render(notes.footnote);
    expect(root.querySelector(".footnote-reference a")?.getAttribute("href")).toBe("#note");
    expect(root.querySelector("#note p")?.textContent).toBe("此处是脚注的内容。");
    expect(root.querySelector("[data-local-file]")).toBeNull();
    const twice = render(notes.repeated);
    expect([...twice.querySelectorAll('a[href="#a"]')].map(a => a.textContent)).toEqual(["1", "1"]);
    expect(twice.querySelector(".footnote-definition strong")?.textContent).toBe("加粗");
    const orphan = render("[^unused]: 仍需显示");
    expect(orphan.textContent).toContain("仍需显示");
  });
  it("escapes definition labels and links to the original ID", () => {
    const root = render('看[^a"><b>]。\n\n[^a"><b>]: 注释');
    expect(root.querySelector("b")).toBeNull();
    expect(decodeURIComponent(root.querySelector("a")!.hash.slice(1))).toBe(root.querySelector(".footnote-definition")!.id);
  });
  it("renders nested task markers as read-only checkboxes and keeps examples literal", () => {
    const boxes = render(notes.tasks).querySelectorAll<HTMLInputElement>('li input[type="checkbox"]:disabled');
    expect([...boxes].map(el => el.checked)).toEqual([true, false, true]);
    const literal = render(notes.literal);
    expect(literal.textContent).toContain("[^missing]");
    expect(literal.querySelector("input, .footnote-reference")).toBeNull();
  });
  it("preserves line breaks and links only the bare URL outside code", () => {
    const root = render(notes.breaks);
    expect(root.querySelectorAll("br")).toHaveLength(1);
    expect([...root.querySelectorAll("a")].map(a => a.href)).toEqual(["https://example.org/report"]);
  });
});

it.each(inlineSpacing)("preserves text and marks only the adjoining edges in $source", ({ source, text, gaps }) => {
  const root = document.createElement("div");
  root.innerHTML = renderMarkdown(source, { todoRefs: true, localImages: true, baseDirectory: "/project" });
  expect(root.textContent?.trim()).toBe(text);
  expect([...root.querySelectorAll("a,code")].map(el => {
    const start = el.hasAttribute("data-md-before"), end = el.hasAttribute("data-md-after");
    return start && end ? "both" : start ? "start" : end ? "end" : "none";
  })).toEqual(gaps);
});

describe("renderMarkdown", () => {
  it("keeps an image with an event handler as text", () => {
    const html = renderMarkdown('<img src=x onerror=alert(1)> **bold**');
    expect(html).not.toContain("<img");
    expect(html).toContain("&lt;img");
    expect(html).toContain("<strong>bold</strong>");
  });

  it("linkifies bare URLs", () => {
    expect(renderMarkdown("see https://example.com")).toContain(
      '<a href="https://example.com">'
    );
  });

  it("keeps local image paths out of the app resource origin when native loading is enabled", () => {
    const html = renderMarkdown("![preview](/tmp/My%20Preview.png)", { localImages: true });
    expect(html).toContain('data-local-image="/tmp/My Preview.png"');
    expect(html).not.toContain("src=");
    expect(html).toContain('alt="preview"');
    expect(renderMarkdown("![remote](https://example.com/image.png)", { localImages: true })).toContain('src="https://example.com/image.png"');
    expect(renderMarkdown("![unsafe](javascript:alert(1))", { localImages: true })).not.toContain("<img");
    expect(renderMarkdown("![unsafe](data:text/html,test)", { localImages: true })).not.toContain("<img");
  });

  it("marks a link to a local file with the path a click names, for hosts that open local files", () => {
    const html = renderMarkdown(
      "[a](docs/a.md:12) [b](/tmp/b%20c.md \"Mine\") [c](file:///tmp/c.md#L3) [d](C:/x/d.md)",
      { localImages: true, baseDirectory: "/project" },
    );
    expect(html).toContain('data-local-file="/project/docs/a.md"');
    expect(html).toContain('data-local-file="/tmp/b c.md"');
    expect(html).toContain('data-local-file="/tmp/c.md"');
    expect(html).toContain('data-local-file="C:/x/d.md"');
    // Hover names the file; a title the author wrote is kept.
    expect(html).toContain('title="/project/docs/a.md"');
    expect(html).toContain('title="Mine"');
    expect(html).not.toContain('title="/tmp/b c.md"');
    // The authored href stays what the WebView-blocking handlers read.
    expect(html).toContain('href="docs/a.md:12"');
  });

  it("preserves Windows dotfile separators in local paths and remote file keys", () => {
    const path = "C:\\My Project\\.github\\ci.yml";
    const source = "[ci](<" + path + "#L7>) ![icon](C:\\repo\\.vscode\\icon.png) [web](https://example.org/v\\.1)";
    const root = document.createElement("div");
    root.innerHTML = renderMarkdown(source, { localImages: true });
    expect(root.querySelector("a")?.dataset.localFile).toBe(path);
    expect(root.querySelector("img")?.dataset.localImage).toBe("C:\\repo\\.vscode\\icon.png");
    expect(root.querySelector('a[href="https://example.org/v.1"]')).not.toBeNull();
    const key = normalizeInlineHref(path)!.refKey;
    root.innerHTML = renderMarkdown(source, {
      remoteInlineAssets: new Map([[key, { refKeys: [key], status: "file", asset: { assetId: "ci", name: "ci.yml", size: 10, mime: "text/plain", isImage: false } }]]),
    });
    expect(root.querySelector("a")?.dataset.remoteInlineAsset).toBe("ci");
  });

  it("decorates the actual file, leaving web, fragment and app targets to their own handlers", () => {
    const root = document.createElement("div");
    root.innerHTML = renderMarkdown(
      "[component](./Login.TSX:12) [config](/tmp/tokens.json?raw) [docs](/docs/) " +
      "[manual.pdf](https://example.org/manual.pdf) [section](#part) [todo](askhuman://todo/abc)",
      { localImages: true, baseDirectory: "/project" },
    );
    const links = Array.from(root.querySelectorAll("a"));
    expect(links.map(a => a.dataset.mdFile)).toEqual(["tsx", "json", "folder", undefined, undefined, undefined]);
    expect(root.textContent?.trim()).toBe("component config docs manual.pdf section todo");
    expect(links[0].getAttribute("href")).toBe("./Login.TSX:12");
  });

  it("keeps the file type on unavailable remote assets without offering navigation", () => {
    const key = normalizeInlineHref("docs/review.pdf")!.refKey;
    const root = document.createElement("div");
    root.innerHTML = renderMarkdown("[report](docs/review.pdf)", {
      remoteInlineAssets: new Map([[key, { refKeys: [key], status: "missing" }]]),
    });
    const file = root.querySelector("a.md-inline-unavailable")!;
    expect(file.getAttribute("data-md-file")).toBe("pdf");
    expect(file.hasAttribute("href")).toBe(false);
  });

  it("marks sole inline-code filename labels on file links without affecting symbols, mixed text, or web links", () => {
    const root = document.createElement("div");
    root.innerHTML = renderMarkdown(
      "[`plan.md`](/project/plan.md) [`AccountCredential.m:1017`](file:///app/AccountCredential.m#L1017) " +
      "[`hasSession`](file:///app/AccountCredential.m#L100) [see `plan.md`](/project/plan.md) " +
      "[`plan.md`](https://example.org/plan.md)",
      { localImages: true, baseDirectory: "/project" },
    );
    const codes = Array.from(root.querySelectorAll("a code"));
    expect(codes.map(code => code.hasAttribute("data-md-file-label"))).toEqual([true, true, false, false, false]);

    const key = normalizeInlineHref("docs/plan.md")!.refKey;
    const remoteRoot = document.createElement("div");
    remoteRoot.innerHTML = renderMarkdown("[`plan.md`](docs/plan.md) [`symbol`](docs/plan.md)", {
      remoteInlineAssets: new Map([[key, { refKeys: [key], status: "file", asset: { assetId: "a1", name: "plan.md", size: 10, mime: "text/markdown", isImage: false } }]]),
    });
    expect(Array.from(remoteRoot.querySelectorAll("a code")).map(code => code.hasAttribute("data-md-file-label"))).toEqual([true, false]);
  });

  it("marks no other link, and nothing at all when the host does not open local files", () => {
    const options = { localImages: true, baseDirectory: "/project" };
    const others = renderMarkdown(
      "[w](https://example.com/a.md) [m](mailto:x@y.z) [h](#section) https://example.com [j](javascript:alert(1)) [t](tel:+123)",
      options,
    );
    expect(others).not.toContain("data-local-file");
    // A relative link has no project to be relative to, so it names no file.
    expect(renderMarkdown("[a](docs/a.md)", { localImages: true })).not.toContain("data-local-file");
    // Console, update notes and confirm cards render without the option and keep their links as they were.
    expect(renderMarkdown("[a](/tmp/a.md)")).not.toContain("data-local-file");
    expect(renderMarkdown("[a](/tmp/a.md)", { baseDirectory: "/project" })).not.toContain("data-local-file");
  });

  it("escapes the path it writes into the markup", () => {
    const html = renderMarkdown("[x](</tmp/a&b\"c.md>)", { localImages: true });
    expect(html).toContain('data-local-file="/tmp/a&amp;b&quot;c.md"');
    expect(html).not.toContain('b"c.md');
  });

  it("wraps fenced code blocks with a localized copy button", () => {
    const html = renderMarkdown("```\nlet x = 1;\n```", {
      copyLabel: "复制",
      copiedLabel: "已复制",
    });
    expect(html).toContain('<div class="code-block" data-default-wrap="true">');
    expect(html).toContain('data-copy="复制"');
    expect(html).toContain('data-copied="已复制"');
  });

  it("escapes HTML in the copy labels", () => {
    const html = renderMarkdown("```\nx\n```", { copyLabel: '"><script>' });
    expect(html).not.toContain('data-copy=""><script>');
  });

  it("marks Mermaid fences without changing ordinary fences", async () => {
    await ensureCodeHighlightReady();
    const mermaid = renderMarkdown("``` Mermaid extra\ngraph TD; A-->B\n```");
    const ordinary = renderMarkdown("```typescript\nconst x = 1\n```");
    const escapedCpp = renderMarkdown("```c\\+\\+\nint main() { return 0; }\n```");

    expect(mermaid).toContain('class="code-block mermaid-block"');
    expect(mermaid).toContain("data-mermaid-pending");
    expect(mermaid).toContain("graph TD; A--&gt;B");
    expect(mermaid).not.toContain('class="ah-hl"');
    expect(ordinary).toContain('<div class="code-block" data-default-wrap="false" data-lang="typescript">');
    expect(ordinary).not.toContain("data-mermaid-pending");
    expect(ordinary).toContain('class="ah-hl"');
    expect(escapedCpp).toContain('data-lang="c++"');
    expect(escapedCpp).toContain('class="ah-hl"');
  });

  it("highlights explicit language fences with dual-theme tokens while leaving unlabeled and plain fences plain", async () => {
    await ensureCodeHighlightReady();
    const host = document.createElement("div");
    host.innerHTML = renderMarkdown([
      "```rust",
      'pub fn greet(name: &str) -> String { format!("hi {name}") }',
      "```",
      "",
      "```",
      "const unlabeled = true;",
      "```",
      "",
      "```text",
      "const explicitText = true;",
      "```",
    ].join("\n"));

    const blocks = host.querySelectorAll(".code-block");
    expect(blocks).toHaveLength(3);
    expect(blocks[0].querySelectorAll(".ah-hl").length).toBeGreaterThan(0);
    expect(blocks[0].querySelector("code")!.textContent).toBe('pub fn greet(name: &str) -> String { format!("hi {name}") }\n');
    expect(blocks[1].querySelectorAll(".ah-hl")).toHaveLength(0);
    expect(blocks[2].querySelectorAll(".ah-hl")).toHaveLength(0);
  });

  it("only treats the first normalized info token as Mermaid", () => {
    expect(renderMarkdown("```not-mermaid mermaid\nx\n```")).not.toContain(
      "data-mermaid-pending",
    );
    expect(renderMarkdown("```mermaidish\nx\n```")).not.toContain(
      "data-mermaid-pending",
    );
  });
  it("defers in-place code upgrade while a non-collapsed selection intersects the code block", async () => {
    await ensureCodeHighlightReady();
    const host = document.createElement("div");
    host.innerHTML = '<div class="code-block" data-lang="ts"><pre><code>const x = 42;\n</code></pre></div>';
    document.body.appendChild(host);
    const code = host.querySelector<HTMLElement>("code")!;
    const sel = window.getSelection()!;
    const range = document.createRange();
    range.setStart(code.firstChild!, 0);
    range.setEnd(code.firstChild!, 7);
    sel.removeAllRanges();
    sel.addRange(range);

    const dispose = attachCodeHighlightUpgrade(host);
    try {
      expect(sel.toString()).toBe("const x");
      expect(code.querySelector(".ah-hl")).toBeNull();
      sel.removeAllRanges();
      document.dispatchEvent(new Event("selectionchange"));
      expect(code.querySelector(".ah-hl")).not.toBeNull();
      expect(code.textContent).toBe("const x = 42;\n");
    } finally {
      dispose();
      sel.removeAllRanges();
      host.remove();
    }
  });

  it("retries in-place code upgrade once temporary find marks are cleared", async () => {
    await ensureCodeHighlightReady();
    const host = document.createElement("div");
    host.innerHTML =
      '<div class="code-block" data-lang="ts"><pre><code><mark class="popup-find-hit">const</mark> x = 42;\n</code></pre></div>';
    document.body.appendChild(host);
    const code = host.querySelector<HTMLElement>("code")!;
    const dispose = attachCodeHighlightUpgrade(host);
    try {
      expect(code.querySelector(".ah-hl")).toBeNull();
      code.textContent = "const x = 42;\n";
      await Promise.resolve();
      expect(code.querySelector(".ah-hl")).not.toBeNull();
      expect(code.textContent).toBe("const x = 42;\n");
    } finally {
      dispose();
      host.remove();
    }
  });

  it("caps total syntax spans across many dense fences in a single rendered document", async () => {
    await ensureCodeHighlightReady();
    const denseBlock = "```json\n[" + Array.from({ length: 1800 }, (_, i) => i % 10).join(",") + "]\n```";
    const doc = Array.from({ length: 20 }, () => denseBlock).join("\n\n");
    const host = document.createElement("div");
    host.innerHTML = renderMarkdown(doc);
    const totalSpans = host.querySelectorAll(".ah-hl").length;
    expect(totalSpans).toBeGreaterThan(0);
    expect(totalSpans).toBeLessThanOrEqual(30_000);
  });
});

describe("references to todos", () => {
  const id = "a1b2c3d4-0000-4000-8000-000000000001";
  const link = `[Fix login](askhuman://todo/${id})`;

  it("become chips that name their todo where the host can open one", () => {
    const html = renderMarkdown(`see ${link} now`, { todoRefs: true });
    expect(html).toContain(`class="md-todo-ref"`);
    expect(html).toContain(`data-todo-ref="${id}"`);
    expect(html).toContain(`href="askhuman://todo/${id}"`);
    expect(html).toContain(">Fix login</a>");
  });

  it("renders non-clickable chips when todoRefs is readonly", () => {
    const html = renderMarkdown(`see ${link} now`, { todoRefs: "readonly" });
    expect(html).toContain(`class="md-todo-ref is-unavailable"`);
    expect(html).toContain(`data-todo-ref="${id}"`);
    expect(html).toContain("data-todo-unavailable");
    expect(html).not.toContain("href=");
    const host = document.createElement("div");
    host.innerHTML = html;
    expect(host.textContent?.trim()).toBe("see Fix login now");
  });

  it("stay plain links elsewhere", () => {
    const html = renderMarkdown(`see ${link} now`);
    expect(html).not.toContain("md-todo-ref");
    expect(html).not.toContain("data-todo-ref");
    expect(html).toContain(">Fix login</a>");
  });

  it("do not turn other links, or a target that is not a reference, into chips", () => {
    const html = renderMarkdown(
      "[docs](https://example.com) [odd](askhuman://todo/a/b) [other](askhuman://other/abc)",
      { todoRefs: true },
    );
    expect(html).not.toContain("md-todo-ref");
  });

  it("do not make a chip of code or an image", () => {
    expect(renderMarkdown(`\`${link}\``, { todoRefs: true })).not.toContain("data-todo-ref");
    expect(renderMarkdown(`!${link}`, { todoRefs: true })).not.toContain("data-todo-ref");
  });

  it("keep the label the author wrote as the only visible text", () => {
    const host = document.createElement("div");
    host.innerHTML = renderMarkdown(`before ${link} after`, { todoRefs: true });
    expect(host.textContent?.trim()).toBe("before Fix login after");
  });

  it("stay chips when the todo's text holds characters that bind tighter than a link", () => {
    // A trailing backslash would escape the closing bracket; a backtick left open by the cut would pair
    // with the one in the code span that follows and swallow the target.
    const texts = [
      "ends with a backslash \\",
      "\\",
      "Handle `ask_later` action in `todo_command.rs` soon",
      "an odd backtick `",
      "see C:\\Users\\me",
    ];
    for (const text of texts) {
      const html = renderMarkdown(`see ${todoLink(text, id)} and \`code\` after`, { todoRefs: true });
      expect(html, JSON.stringify(text)).toContain(`data-todo-ref="${id}"`);
      expect(html, JSON.stringify(text)).toContain("<code>code</code>");
    }
  });
});

describe("references to Agent sessions", () => {
  const link = "[Fix login](askhuman://agent/Codex:0195a1b2-3c4d-7e8f)";

  it("become md-agent-ref chips with normalized kind and key when agentRefs is enabled", () => {
    const html = renderMarkdown(`see ${link} now`, { agentRefs: true });
    expect(html).toContain(`class="md-agent-ref"`);
    expect(html).toContain(`data-agent-ref="codex:0195a1b2-3c4d-7e8f"`);
    expect(html).toContain(`data-agent-kind="codex"`);
    expect(html).toContain(`href="askhuman://agent/codex:0195a1b2-3c4d-7e8f"`);
    expect(html).toContain(">Fix login</a>");
  });

  it("stay plain links when agentRefs is omitted, and ignore invalid agent targets, code, and images", () => {
    expect(renderMarkdown(`see ${link} now`)).not.toContain("md-agent-ref");
    expect(
      renderMarkdown(
        "[bad](askhuman://agent/unknown:abcd1234) [short](askhuman://agent/codex:ab) [dots](askhuman://agent/codex:a..b)",
        { agentRefs: true },
      ),
    ).not.toContain("md-agent-ref");
    expect(renderMarkdown(`\`${link}\``, { agentRefs: true })).not.toContain("data-agent-ref");
    expect(renderMarkdown(`!${link}`, { agentRefs: true })).not.toContain("data-agent-ref");
  });
});

describe("handleCodeCopyClick", () => {
  function renderIntoDom(markdown: string): HTMLElement {
    const host = document.createElement("div");
    host.innerHTML = renderMarkdown(markdown);
    document.body.appendChild(host);
    return host;
  }

  it("copies the sibling code text when the copy button is clicked", async () => {
    const writeText = vi.fn(async () => {});
    Object.defineProperty(navigator, "clipboard", {
      value: { writeText },
      configurable: true,
    });

    const host = renderIntoDom("```\nlet x = 1;\n```");
    const btn = host.querySelector(".code-copy")!;
    const event = new MouseEvent("click", { bubbles: true });
    Object.defineProperty(event, "target", { value: btn });

    expect(handleCodeCopyClick(event)).toBe(true);
    expect(writeText).toHaveBeenCalledWith("let x = 1;\n");
    host.remove();
  });

  it("ignores clicks outside a copy button", () => {
    const host = renderIntoDom("plain paragraph");
    const p = host.querySelector("p")!;
    const event = new MouseEvent("click", { bubbles: true });
    Object.defineProperty(event, "target", { value: p });

    expect(handleCodeCopyClick(event)).toBe(false);
    host.remove();
  });
});
