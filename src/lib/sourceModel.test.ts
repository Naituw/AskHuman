import { beforeAll, describe, expect, it } from "vitest";
import { LiveTokenizer } from "@pierre/highlights/core";
import theme from "@pierre/highlights/themes/github-light-default";
import { ensureCodeHighlightLoaded } from "./codeHighlight";
import { findAllRanges } from "./findInDom";
import { foldText, MAX_QUOTE_CHARS, middleTruncate, relocate } from "./annotations";
import {
  ChunkVirtualizer, SOURCE_FIND_MAX_MATCHES, filenameLanguageHint, findSourceMatches, findsOnSourceLine,
  lineIndexForOffset, relocateSourceNotes, renderDecoratedLineHtml, sliceNotesByLine, sourceQuote, splitSourceLines,
} from "./sourceModel";

describe("source coordinates", () => {
  beforeAll(async () => { await ensureCodeHighlightLoaded(); });
  it.each(["", "\r", "\n", "\r\n", "a\rb\r\nc\n", "📝\n\n\r\n\r漢字", "\r\r\n\n"])(
    "agrees with LiveTokenizer on %j, including its last line", text => {
      const { lines, lineStarts, lineEnds } = splitSourceLines(text);
      const lexer = new LiveTokenizer({ code: text, lang: "ts", theme });
      try {
        expect(lines).toHaveLength(lexer.lineCount);
        lines.forEach((line, i) => {
          expect(line).toBe(lexer.getLineText(i));
          expect(line).toBe(text.slice(lineStarts[i], lineEnds[i]));
          const next = lineStarts[i + 1] ?? text.length + 1;
          for (let at = lineStarts[i]; at < next; at++) expect(lineIndexForOffset(lineStarts, at)).toBe(i);
        });
      } finally {
        lexer.dispose();
      }
    },
  );

  it("keeps mixed line endings and surrogate pairs in original UTF-16 coordinates", () => {
    const index = splitSourceLines("📝\r\na\rb\n");
    expect(index.lines).toEqual(["📝", "a", "b", ""]);
    expect(index.lineStarts).toEqual([0, 4, 6, 8]);
    expect(index.lineEnds).toEqual([2, 5, 7, 8]);
    expect(lineIndexForOffset(index.lineStarts, -1)).toBe(0);
    expect(lineIndexForOffset(index.lineStarts, 999)).toBe(3);
  });
});

it("maps basenames before extensions, independent of path, case and surrounding spaces", () => {
  const examples = {
    dockerfile: "Dockerfile Dockerfile.dev build.Dockerfile",
    makefile: "Makefile GNUmakefile BSDmakefile",
    cmake: "CMakeLists.txt",
    toml: "Cargo.lock Pipfile poetry.lock uv.lock",
    ruby: "Gemfile Rakefile Podfile Fastfile Brewfile Vagrantfile",
    bash: ".bashrc .bash_profile .zshrc .zprofile .zshenv .profile",
    ini: ".gitignore .dockerignore .editorconfig .npmrc .gitconfig a.xcconfig b.properties c.cfg d.conf",
    dotenv: ".env .env.local .env.production.log",
    xml: "a.plist a.svg a.xaml a.csproj a.props a.targets",
    typescript: "a.mts a.cts a.ets a.arkts",
    json: "a.jsonl a.ndjson",
    markdown: "a.mdown a.mkd",
    diff: "a.patch",
    html: "a.htm",
    kotlin: "a.kt a.kts",
    objc: "a.m a.mm",
    ts: "app.d.ts",
    swift: "View.SWIFT",
    xyz: "unknown.XYZ",
  };
  for (const [hint, names] of Object.entries(examples)) {
    for (const name of names.split(" ")) {
      expect(filenameLanguageHint(`dir.with.dot/next\\  ${name}  `), name).toBe(hint);
    }
  }
  for (const ext of "txt log csv tsv plain plaintext text ansi mermaid mmd pbxproj lock".split(" ")) {
    expect(filenameLanguageHint("a." + ext), ext).toBeNull();
  }
  for (const name of [undefined, null, "", "a/b", ".ts", "name.", ".hidden", "a.ts/"]) {
    expect(filenameLanguageHint(name)).toBeNull();
  }
});

describe("full-file Find", () => {
  it("reports non-overlapping occurrences per line, including the 100,000th line", () => {
    const index = splitSourceLines("aaaa" + "\n".repeat(99_999) + "📝AA");
    expect(findSourceMatches(index, "", false)).toEqual([]);
    expect(findSourceMatches(index, "aa", true)).toHaveLength(2);
    expect(findSourceMatches(index, "aa", false)).toEqual([
      { line: 0, start: 0, end: 2, occurrence: 0, docStart: 0, docEnd: 2 },
      { line: 0, start: 2, end: 4, occurrence: 1, docStart: 2, docEnd: 4 },
      { line: 99_999, start: 2, end: 4, occurrence: 0, docStart: 100_005, docEnd: 100_007 },
    ]);
  });

  it("keeps a multiline hit as one result with a first-line slice", () => {
    const index = splitSourceLines("xxA\r\nB\rC\nxXA\r\nB\rC");
    const hits = findSourceMatches(index, "a\r\nb\rc", false);
    expect(hits.map(h => [h.line, h.start, h.end, h.occurrence])).toEqual([[0, 2, 3, 0], [3, 2, 3, 0]]);
    for (const hit of hits) expect(index.fullText.slice(hit.docStart, hit.docEnd)).toBe("A\r\nB\rC");
    expect(findSourceMatches(index, "a\nb", false)).toEqual([]);
  });

  it("matches DOM Find for dotted I, sigma, astral text and literal punctuation", () => {
    const text = "İxΑΣ.X📚Σ.iİ";
    for (const query of ["i", "İ", "σ", "ς", ".", "x", "X📚Σ"]) {
      const hits = findSourceMatches(splitSourceLines(text), query, false);
      expect(hits.map(({ start, end }) => ({ start, end }))).toEqual(findAllRanges(text, query, false));
    }
  });
});

describe("raw notes", () => {
  it("reserves verified quotes first, relocates to the nearest free folded quote and leaves lost notes alone", () => {
    const text = "a b then a\t b then a  b";
    const notes = [
      { id: 1, start: 11, end: 15, quote: "a b" },
      { id: 2, start: 9, end: 13, quote: "a b" },
      { id: 3, start: 1, end: 2, quote: "gone" },
    ];
    const el = document.createElement("div");
    el.textContent = text;
    const result = relocateSourceNotes(text, notes);
    expect(result).toEqual(relocate(el, notes));
    expect(result.map(p => [p.located, p.start])).toEqual([[true, 19], [true, 9], [false, 1]]);
  });

  it("verifies 2,000-code-point truncated quotes only at their stored offsets", () => {
    const text = "📝".repeat(1200) + " \n " + "z".repeat(1200);
    const quote = middleTruncate(foldText(text), MAX_QUOTE_CHARS);
    expect(sourceQuote(text)).toBe(quote);
    const note = { id: 4, start: 0, end: text.length, quote };
    expect(relocateSourceNotes(text, [note])[0].located).toBe(true);
    expect(relocateSourceNotes("moved " + text, [note])[0].located).toBe(false);
  });

  it("skips empty slices and puts one badge on the last piece even when a range ends in CRLF", () => {
    const index = splitSourceLines("ab\r\n\ncd\r\nef");
    const placement = { id: 5, n: 2, start: 1, end: 9, located: true };
    const lines = sliceNotesByLine(index, [placement, { ...placement, id: 6, located: false }]);
    expect([...lines]).toEqual([
      [0, [{ id: 5, n: 2, start: 1, end: 2, isLast: false }]],
      [2, [{ id: 5, n: 2, start: 0, end: 2, isLast: true }]],
    ]);
  });
});

describe("line decoration", () => {
  it("merges all four layers at their boundaries, escapes text and draws only one final badge", () => {
    const line = "ab📝cd<&>\r\"'\t ";
    const el = document.createElement("div");
    el.innerHTML = renderDecoratedLineHtml(line, [
      { start: 4, end: 7, style: "--hl-l:blue;" },
      { start: -1, end: 4, style: "--hl-l:red;" },
    ], {
      finds: [{ start: 2, end: 6, current: true }, { start: 7, end: 100, current: false }],
      notes: [{ start: 1, end: 8, id: 42, n: 3, isLast: true }],
      draft: { start: 4, end: 5 },
    });
    expect(el.textContent).toBe(line);
    expect(el.children.length).toBeGreaterThan(5);
    expect(el.querySelector(".an-draft[data-annotation-draft] .an-mark .popup-find-hit-current .ah-hl")?.textContent).toBe("c");
    expect(el.querySelectorAll(".an-last")).toHaveLength(1);
    expect(el.querySelector('.an-last[data-annotation-id="42"][data-annotation-n="3"]')?.textContent).toBe("&");
    expect(el.querySelectorAll(".popup-find-hit-current")).toHaveLength(3);
  });

  it("never pads an empty line or turns source text into HTML", () => {
    expect(renderDecoratedLineHtml("", null)).toBe("");
    expect(renderDecoratedLineHtml("<a>\r&'\"", null)).toBe("&lt;a&gt;&#13;&amp;&#39;&quot;");
  });
});

describe("ChunkVirtualizer", () => {
  it("mounts through 400 lines inline and uses exclusive chunk ends and exact spacers above that", () => {
    const v = new ChunkVirtualizer().estimate(400, [], 20, false, 0);
    expect(v.visibleChunks(300, 40, 0)).toEqual({ startChunk: 0, endChunk: 5, topSpacer: 0, bottomSpacer: 0 });
    v.estimate(401, [], 20, false, 0);
    expect(v.totalHeight()).toBe(8020);
    expect(v.scrollTopForLine(400)).toBe(8000);
    expect(v.visibleChunks(1600, 1600, 0)).toEqual({ startChunk: 1, endChunk: 2, topSpacer: 1600, bottomSpacer: 4820 });
    expect(v.visibleChunks(1600, 1600, 1)).toEqual({ startChunk: 0, endChunk: 3, topSpacer: 0, bottomSpacer: 3220 });
    expect(v.visibleChunks(8000, 600, 0).endChunk).toBe(6);
  });

  it("estimates wrapped rows, shifts later chunks by measured deltas and forgets measurements on reflow", () => {
    const lengths = Array(500).fill(0);
    lengths[2] = 21;
    const v = new ChunkVirtualizer().estimate(500, lengths, 10, true, 10);
    expect(v.scrollTopForLine(3)).toBe(50);
    expect(v.totalHeight()).toBe(5020);
    expect(v.updateChunkHeight(0, 900)).toBe(80);
    expect(v.updateChunkHeight(0, 900)).toBe(0);
    expect(v.updateChunkHeight(0, 900.4)).toBe(0);
    expect(v.updateChunkHeight(0, 899.6)).toBe(0);
    expect(v.updateChunkHeight(1, 760)).toBe(-40);
    expect(v.scrollTopForLine(160)).toBe(1660);
    expect(v.visibleChunks(1660, 70, 0).topSpacer).toBe(1660);
    expect(v.totalHeight()).toBe(5060);
    expect(v.estimate(500, lengths, 10, false, 0).totalHeight()).toBe(5000);
  });

  it("caps total Find matches and dense single-line spans while always keeping the active hit", () => {
    const dense = splitSourceLines("0".repeat(1200));
    const capped = findSourceMatches(dense, "0", true, 600);
    expect(capped).toHaveLength(600);
    expect(SOURCE_FIND_MAX_MATCHES).toBe(50_000);
    const spans = findsOnSourceLine(capped, 550, 0, 1200, 100);
    expect(spans).toHaveLength(101);
    expect(spans[spans.length - 1]).toEqual({ start: 550, end: 551, current: true });
  });

  it("pins nearby selection chunks with exact spacers without mounting distant jumps", () => {
    const v = new ChunkVirtualizer().estimate(2000, [], 20, false, 0);
    const pinned = v.visibleChunks(3200, 400, 0, { startChunk: 0, endChunk: 2 });
    expect(pinned.startChunk).toBe(0);
    expect(pinned.topSpacer).toBe(0);
    expect(pinned.endChunk).toBeGreaterThanOrEqual(3);
    const unpinned = v.visibleChunks(36_000, 400, 0, { startChunk: 0, endChunk: 1 });
    expect(unpinned.startChunk).toBeGreaterThan(15);
  });
});
