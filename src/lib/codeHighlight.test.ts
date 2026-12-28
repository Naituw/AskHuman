import { beforeAll, describe, expect, it, vi } from "vitest";
import { LiveTokenizer } from "@pierre/highlights/core";
import {
  createSourceHighlighter,
  ensureCodeHighlightLoaded,
  highlightCodeElement,
  highlightCodeHtml,
  isCodeHighlightReady,
  languageForFilename,
  MAX_HIGHLIGHT_CHARS,
  MAX_HIGHLIGHT_SPANS,
  normalizeHighlightLanguage,
  SOURCE_HIGHLIGHT_MAX_BYTES,
  SOURCE_HIGHLIGHT_MAX_LINES,
  SOURCE_MAX_TOKENIZED_LINE_LENGTH,
} from "./codeHighlight";

beforeAll(async () => {
  await ensureCodeHighlightLoaded();
});

describe("codeHighlight (@pierre/highlights)", () => {
  it("loads the WASM lexer runtime once and stays ready", () => {
    expect(isCodeHighlightReady()).toBe(true);
  });

  it("normalizes common language aliases and skips plain, ansi, and mermaid fences", () => {
    expect(normalizeHighlightLanguage("TS")).toBe("ts");
    expect(normalizeHighlightLanguage("rust title=main.rs")).toBe("rust");
    expect(normalizeHighlightLanguage("gitignore")).toBe("ini");
    expect(normalizeHighlightLanguage("arkts")).toBe("typescript");
    expect(normalizeHighlightLanguage("swift")).toBe("swift");
    expect(normalizeHighlightLanguage("")).toBeNull();
    expect(normalizeHighlightLanguage("   ")).toBeNull();
    expect(normalizeHighlightLanguage("text")).toBeNull();
    expect(normalizeHighlightLanguage("plaintext")).toBeNull();
    expect(normalizeHighlightLanguage("ansi")).toBeNull();
    expect(normalizeHighlightLanguage("mermaid")).toBeNull();
    expect(normalizeHighlightLanguage("unknown-nonexistent-lang-xyz")).toBeNull();
  });

  it("highlights supported languages with dual-theme CSS variables while preserving exact UTF-16 text", () => {
    const samples: Array<[string, string]> = [
      ["ts", "export const greeting = `hello ${name}`;\r\n// 日本語コメント 🚀\r\nreturn a < b && c > 0;\n"],
      ["rust", "pub fn add(a: i32, b: i32) -> i32 {\n    let s = \"a < b & c\";\n    a + b\n}"],
      ["swift", "struct Item: Sendable {\n    let count: Int = 42 // 中文\n}"],
      ["bash", "echo \"hello\" | grep -E 'foo' && exit 0"],
      ["json", "{\"enabled\": true, \"count\": 3, \"tags\": [\"a\", \"b\"]}"],
    ];
    for (const [lang, code] of samples) {
      const html = highlightCodeHtml(code, lang);
      expect(html, lang).not.toBeNull();
      expect(html!, lang).toContain('class="ah-hl"');
      expect(html!, lang).toContain("--hl-l:");
      expect(html!, lang).toContain("--hl-d:");
      const el = document.createElement("code");
      el.innerHTML = html!;
      expect(el.textContent, `${lang} exact UTF-16 roundtrip`).toBe(code);
      if (code.includes("\r\n")) {
        expect(html!, `${lang} CRLF encoded to survive innerHTML`).toContain("&#13;\n");
      }
    }
    const loneCr = "const a = 1;\rconst b = 2;";
    const crHtml = highlightCodeHtml(loneCr, "ts");
    expect(crHtml).not.toBeNull();
    const crEl = document.createElement("code");
    crEl.innerHTML = crHtml!;
    expect(crEl.textContent).toBe(loneCr);
  });

  it("returns null for unlabeled/plain blocks, oversized blocks, and dense blocks exceeding MAX_HIGHLIGHT_SPANS", () => {
    expect(highlightCodeHtml("const x = 1;", "")).toBeNull();
    expect(highlightCodeHtml("const x = 1;", "text")).toBeNull();
    expect(highlightCodeHtml("const x = 1;", "mermaid")).toBeNull();
    const oversized = "const a = 1;\n".repeat(Math.ceil((MAX_HIGHLIGHT_CHARS + 100) / 13));
    expect(oversized.length).toBeGreaterThan(MAX_HIGHLIGHT_CHARS);
    expect(highlightCodeHtml(oversized, "ts")).toBeNull();
    // A dense numeric JSON array produces ~1 span per number + comma and must fall back cleanly.
    const denseJson = `[${Array.from({ length: Math.ceil(MAX_HIGHLIGHT_SPANS / 2) + 200 }, (_, i) => i % 10).join(",")}]`;
    expect(denseJson.length).toBeLessThan(MAX_HIGHLIGHT_CHARS);
    expect(highlightCodeHtml(denseJson, "json")).toBeNull();

    // Shared per-document span budget caps aggregate spans across repeated fences, including cache hits.
    const smallJson = "[1,2,3,4,5]";
    const budget = { remaining: 12 };
    expect(highlightCodeHtml(smallJson, "json", budget)).not.toBeNull();
    expect(budget.remaining).toBeLessThan(12);
    // Second identical (cached) fence exceeds the remaining budget and falls back to plain text.
    expect(highlightCodeHtml(smallJson, "json", { remaining: 3 })).toBeNull();
  });

  it("emits GitHub Default light and dark dual-theme token colors", () => {
    const html = highlightCodeHtml("export const ok = true;", "ts");
    expect(html).not.toBeNull();
    // GitHub Light Default keyword crimson (#cf222eff) + GitHub Dark Default coral (#ff7b72).
    expect(html!.toLowerCase()).toContain("--hl-l:#cf222e");
    expect(html!.toLowerCase()).toContain("--hl-d:#ff7b72");
  });

  it("upgrades code elements in place and refuses to clobber marks, existing tokens, or active selections", () => {
    const plain = document.createElement("code");
    plain.textContent = "const x = 42;";
    expect(highlightCodeElement(plain, "ts")).toBe(true);
    expect(plain.querySelector(".ah-hl")).not.toBeNull();
    expect(plain.textContent).toBe("const x = 42;");
    // Second call is a no-op once marked highlighted.
    expect(highlightCodeElement(plain, "ts")).toBe(false);

    // Synchronously highlighted elements without data-ah-highlighted are recognized and not re-highlighted.
    const preHighlighted = document.createElement("code");
    preHighlighted.innerHTML = '<span class="ah-hl">const</span> x = 1;';
    expect(highlightCodeElement(preHighlighted, "ts")).toBe(false);
    expect(preHighlighted.dataset.ahHighlighted).toBe("1");

    const marked = document.createElement("code");
    marked.innerHTML = 'const <mark class="an-mark">x</mark> = 42;';
    expect(highlightCodeElement(marked, "ts")).toBe(false);
    expect(marked.querySelector("mark.an-mark")).not.toBeNull();

    // Non-collapsed selection inside the element blocks in-place mutation.
    const selected = document.createElement("code");
    selected.textContent = "const x = 42;";
    document.body.appendChild(selected);
    const range = document.createRange();
    range.setStart(selected.firstChild!, 0);
    range.setEnd(selected.firstChild!, 7);
    const sel = window.getSelection()!;
    sel.removeAllRanges();
    sel.addRange(range);
    try {
      expect(highlightCodeElement(selected, "ts")).toBe(false);
      expect(sel.toString()).toBe("const x");
      sel.removeAllRanges();
      expect(highlightCodeElement(selected, "ts")).toBe(true);
      expect(selected.querySelector(".ah-hl")).not.toBeNull();
    } finally {
      sel.removeAllRanges();
      selected.remove();
    }
  });
});

describe("source highlighting", () => {
  it("validates filename hints against the loaded language registry", () => {
    expect(languageForFilename("project/App.kt")).toBe("kotlin");
    expect(languageForFilename("Dockerfile.dev")).toBe("dockerfile");
    expect(languageForFilename("index.d.ts")).toBe("ts");
    expect(languageForFilename("test.mm")).toBe("objc");
    expect(languageForFilename(".env.local")).toBe("dotenv");
    for (const name of ["unknown.unknown-language", "plain.txt", ".hidden", null]) {
      expect(languageForFilename(name)).toBeNull();
      expect(createSourceHighlighter("const n = 1", name, { isFilename: true })).toBeNull();
    }
  });

  it("uses the shared lexer through 32,768 characters, with line-local coordinates on mixed endings", () => {
    const live = vi.spyOn(LiveTokenizer.prototype, "getLineTokens");
    const code = "📝\rconst x = 1;\r\n\n".padEnd(32_768, " ");
    const highlighter = createSourceHighlighter(code, "index.ts", { isFilename: true })!;
    try {
      expect(highlighter.lineCount).toBe(4);
      highlighter.ensureLine(1);
      const tokens = highlighter.getLineTokens(1)!;
      expect(tokens[0]).toMatchObject({ start: 0, style: expect.stringMatching(/--hl-l:#cf222e.*--hl-d:#ff7b72/i) });
      expect(tokens[tokens.length - 1].end).toBe("const x = 1;".length);
      expect(highlighter.getLineTokens(2)).toBeNull();
      expect(highlighter.getLineTokens(3)).toBeNull();
      expect(live).not.toHaveBeenCalled();
    } finally {
      highlighter.dispose();
      live.mockRestore();
    }
    expect(highlighter.getLineTokens(1)).toBeNull();
  });

  it.each([0, 40_000])("skips a 1,000-unit line without losing the next line (padding %i)", padding => {
    const line = "const value = 123;".padEnd(SOURCE_MAX_TOKENIZED_LINE_LENGTH - 1, " ");
    const code = line + "\r" + line + " \nlet next = true;\r\n" + "x".repeat(padding);
    const h = createSourceHighlighter(code, "typescript")!;
    try {
      h.ensureLine(2);
      expect(h.getLineTokens(0)?.length).toBeGreaterThan(1);
      expect(h.getLineTokens(1)).toBeNull();
      expect(h.getLineTokens(2)?.[0].style).toContain("--hl-d:");
      expect(h.lineCount).toBe(4);
    } finally {
      h.dispose();
    }
  });

  it("flushes through an unmaterialized line once, coalesces deferred batches and releases the live lexer", async () => {
    const flush = vi.spyOn(LiveTokenizer.prototype, "flush");
    const dispose = vi.spyOn(LiveTokenizer.prototype, "dispose");
    const onDefer = vi.fn();
    const code = "export const x = 123;\n".repeat(3000);
    const h = createSourceHighlighter(code, "ts", { initialLines: 0, onDefer })!;
    try {
      expect(h.lineCount).toBe(3001);
      expect(h.getLineTokens(2500)).toBeNull();
      h.ensureLine(2500);
      h.ensureLine(2510);
      expect(flush).toHaveBeenCalledExactlyOnceWith(2620);
      expect(h.getLineTokens(2500)?.[0]).toMatchObject({ start: 0, style: expect.stringMatching(/--hl-l:.*--hl-d:/) });
      h.ensureLine(2999);
      expect(flush).toHaveBeenLastCalledWith(3001);
      expect(onDefer).not.toHaveBeenCalled();
      await new Promise(requestAnimationFrame);
      expect(onDefer).toHaveBeenCalledTimes(1);
      h.dispose();
      h.dispose();
      expect(dispose).toHaveBeenCalledTimes(1);
      expect(h.getLineTokens(2500)).toBeNull();
      h.ensureLine(2500);
    } finally {
      h.dispose();
      flush.mockRestore();
      dispose.mockRestore();
    }
  });

  it("drops queued notifications on disposal", async () => {
    const onDefer = vi.fn();
    const h = createSourceHighlighter("let n = 0;\n".repeat(3500), "ts", { initialLines: 0, onDefer })!;
    h.ensureLine(20);
    h.dispose();
    await new Promise(requestAnimationFrame);
    expect(onDefer).not.toHaveBeenCalled();
  });

  it("enforces the original UTF-8 byte limit and counts trailing lines, even with lone CR", () => {
    const exactBytes = "é".repeat(SOURCE_HIGHLIGHT_MAX_BYTES / 2);
    expect(createSourceHighlighter(exactBytes + "a", "ts")).toBeNull();
    expect(createSourceHighlighter("x".repeat(SOURCE_HIGHLIGHT_MAX_BYTES + 1), "ts")).toBeNull();
    const bytes = createSourceHighlighter(exactBytes, "ts", { initialLines: 0 });
    expect(bytes?.lineCount).toBe(1);
    bytes?.dispose();
    expect(createSourceHighlighter("\r".repeat(SOURCE_HIGHLIGHT_MAX_LINES), "ts")).toBeNull();
    const lines = createSourceHighlighter("\r\n".repeat(SOURCE_HIGHLIGHT_MAX_LINES - 1), "ts", { initialLines: 0 });
    expect(lines?.lineCount).toBe(100_000);
    lines?.dispose();
  });
});
