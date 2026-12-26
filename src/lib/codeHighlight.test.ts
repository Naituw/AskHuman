import { beforeAll, describe, expect, it } from "vitest";
import {
  ensureCodeHighlightLoaded,
  highlightCodeElement,
  highlightCodeHtml,
  isCodeHighlightReady,
  MAX_HIGHLIGHT_CHARS,
  MAX_HIGHLIGHT_SPANS,
  normalizeHighlightLanguage,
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
