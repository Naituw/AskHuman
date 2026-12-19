// @vitest-environment node
import { describe, expect, it } from "vitest";
import {
  buildSandboxedHtmlDocument,
  clampInlineHeight,
  HTML_INLINE_DEFAULT_HEIGHT,
  HTML_INLINE_MAX_HEIGHT,
  HTML_INLINE_MIN_HEIGHT,
  HTML_SANDBOX_CSP,
  HTML_SANDBOX_DATA_PREFIX,
  HTML_SANDBOX_SCHEME,
  HTML_SEAMLESS_MAX_HEIGHT,
  HTML_SEAMLESS_MIN_HEIGHT,
  isAllowedExternalHref,
  parseCanvasColor,
  parseHtmlFenceMode,
  parseSandboxMessage,
  recallInlineHeight,
  registerSandboxUrl,
  rememberInlineHeight,
  SEAMLESS_HEIGHT_LIMITS,
  sourceHeightKey,
} from "./htmlSandbox";
import { readHostSandboxTokens } from "./htmlSandboxTokens";
import { buildFindBootstrap } from "./htmlFind";
import { buildAnnotatorBootstrap } from "./htmlAnnotations";

/** The lines of the theme stylesheet a sandbox document carries (one rule per line). */
function themeCssOf(doc: string): string[] {
  const css = /<style data-ah-sandbox-theme>([\s\S]*?)<\/style>/.exec(doc)?.[1];
  expect(css, "the document carries its theme stylesheet").toBeTruthy();
  return (css as string).split("\n");
}

describe("htmlSandbox", () => {
  it("detects explicit html preview fences vs plain html fences", () => {
    expect(parseHtmlFenceMode("html preview")).toBe("auto");
    expect(parseHtmlFenceMode("HTML   Preview")).toBe("auto");
    expect(parseHtmlFenceMode("htm preview")).toBe("auto");
    expect(parseHtmlFenceMode("html")).toBe("manual");
    expect(parseHtmlFenceMode("htm")).toBe("manual");
    expect(parseHtmlFenceMode("html title=demo")).toBe("manual");
    expect(parseHtmlFenceMode("javascript")).toBeNull();
    expect(parseHtmlFenceMode("mermaid")).toBeNull();
    expect(parseHtmlFenceMode("")).toBeNull();
  });

  it("prepends offline CSP and bridge script ahead of author head content", () => {
    const doc = buildSandboxedHtmlDocument({
      source: "<!doctype html><html><head><title>Demo</title><script>alert(1)</script></head><body><p>Hi</p></body></html>",
      theme: "dark",
      nonce: "nonce-123",
      measureHeight: true,
    });
    const cspIdx = doc.indexOf(HTML_SANDBOX_CSP);
    const bridgeIdx = doc.indexOf("data-ah-sandbox-bridge");
    const authorScriptIdx = doc.indexOf("<script>alert(1)</script>");
    expect(cspIdx).toBeGreaterThan(-1);
    expect(bridgeIdx).toBeGreaterThan(cspIdx);
    expect(authorScriptIdx).toBeGreaterThan(bridgeIdx);
    expect(doc).toContain("--ah-bg: #1e1e20");
    expect(doc).toContain("ah-html-height");
  });

  it("injects the find runtime only on request, ahead of author scripts and behind the bridge", async () => {
    const options = {
      source: "<!doctype html><html><head><script>alert(1)</script></head><body><p>Hi</p></body></html>",
      theme: "light" as const,
      nonce: "nonce-find",
      measureHeight: false,
    };
    const plain = buildSandboxedHtmlDocument(options);
    expect(plain).not.toContain("data-ah-sandbox-find");
    expect(plain).not.toContain("ah-html-find");

    const doc = await buildSandboxedHtmlDocument({ ...options, enableFind: true });
    const bridgeIdx = doc.indexOf("data-ah-sandbox-bridge");
    const findIdx = doc.indexOf("data-ah-sandbox-find");
    expect(findIdx).toBeGreaterThan(bridgeIdx);
    expect(doc.indexOf("<script>alert(1)</script>")).toBeGreaterThan(findIdx);
    const bootstrap = buildFindBootstrap("nonce-find", "light");
    const start = doc.indexOf(bootstrap);
    expect(start).toBeGreaterThan(findIdx);
    expect(doc.slice(start + bootstrap.length, start + bootstrap.length + "</script>".length)).toBe("</script>");
  });

  it("registers both deferred scripts in order and with the original nonce and selection mode", async () => {
    const doc = buildSandboxedHtmlDocument({
      source: "<p>preview</p>", theme: "dark", nonce: "fresh", measureHeight: true,
      enableAnnotator: "selection", enableFind: true,
    });
    let registered = "";
    await registerSandboxUrl(doc, async html => { registered = html; return "token"; }, token => token);
    expect(registered).toContain(
      `<script data-ah-sandbox-annotator>${buildAnnotatorBootstrap("fresh", true)}</script>\n` +
      `<script data-ah-sandbox-find>${buildFindBootstrap("fresh", "dark")}</script>`,
    );
  });

  it("wraps bare HTML fragments into a complete themed document", () => {
    const doc = buildSandboxedHtmlDocument({
      source: "<div class='card'>Hello</div>",
      theme: "light",
      nonce: "n-1",
      measureHeight: false,
    });
    expect(doc).toContain('<!doctype html>\n<html data-theme="light">');
    expect(doc).toContain(HTML_SANDBOX_CSP);
    expect(doc).toContain("<div class='card'>Hello</div>");
    expect(doc).not.toContain("ah-html-height");
  });

  it("allows only http, https, and mailto external hrefs", () => {
    expect(isAllowedExternalHref("https://example.com/docs?a=1")).toBe(true);
    expect(isAllowedExternalHref("http://localhost:3000")).toBe(true);
    expect(isAllowedExternalHref("mailto:test@example.com")).toBe(true);
    expect(isAllowedExternalHref("javascript:alert(1)")).toBe(false);
    expect(isAllowedExternalHref("file:///etc/passwd")).toBe(false);
    expect(isAllowedExternalHref("data:text/html,<h1>x</h1>")).toBe(false);
    expect(isAllowedExternalHref("./relative.html")).toBe(false);
    expect(isAllowedExternalHref("")).toBe(false);
  });

  it("validates sandbox messages by nonce, protocol, and clamps heights", () => {
    expect(
      parseSandboxMessage({ type: "ah-html-height", nonce: "wrong", height: 200 }, "ok"),
    ).toBeNull();
    expect(
      parseSandboxMessage({ type: "ah-html-height", nonce: "ok", height: 20 }, "ok"),
    ).toEqual({ type: "height", height: HTML_INLINE_MIN_HEIGHT });
    expect(
      parseSandboxMessage({ type: "ah-html-height", nonce: "ok", height: 9999 }, "ok"),
    ).toEqual({ type: "height", height: HTML_INLINE_MAX_HEIGHT });
    expect(
      parseSandboxMessage({ type: "ah-html-open-link", nonce: "ok", href: "https://example.com" }, "ok"),
    ).toEqual({ type: "openLink", href: "https://example.com" });
    expect(
      parseSandboxMessage({ type: "ah-html-open-link", nonce: "ok", href: "file:///etc/passwd" }, "ok"),
    ).toBeNull();
    expect(clampInlineHeight(Number.NaN)).toBe(220);
  });

  describe("host theme tokens", () => {
    const base = { source: "<p>Hi</p>", theme: "light" as const, nonce: "n-tok" };
    const names = ["--background", "--foreground", "--primary", "--muted-foreground", "--border", "--viz-series-1", "--viz-series-6", "--font-sans", "--font-size-base"];

    it("gives every kind of sandbox document the variables a page written for another agent host expects", () => {
      const documents = [
        buildSandboxedHtmlDocument({ ...base, measureHeight: false }),
        buildSandboxedHtmlDocument({ ...base, measureHeight: true }),
        buildSandboxedHtmlDocument({ ...base, measureHeight: true, presentation: "seamless" }),
        buildSandboxedHtmlDocument({ ...base, measureHeight: false, presentation: "seamless" }),
      ];
      for (const doc of documents) {
        for (const name of names) expect(doc).toContain(`${name}:`);
        // What the pages written for this app already use stays as it was.
        expect(doc).toContain("--ah-bg: #ffffff");
        expect(doc).toContain("--ah-accent: #007aff");
      }
    });

    it("writes the values it was given, and the theme's own colours for dark", () => {
      const host = { ...readHostSandboxTokens(null, "light"), text: "#0a0b0c", fontSize: "16px" };
      const doc = buildSandboxedHtmlDocument({ ...base, measureHeight: true, hostTokens: host });
      expect(doc).toContain("--foreground: #0a0b0c;");
      expect(doc).toContain("--font-size-base: 16px;");
      const dark = buildSandboxedHtmlDocument({ ...base, theme: "dark", measureHeight: false });
      expect(dark).toContain("--background: #1e1e1e;");
    });
  });

  describe("seamless presentation", () => {
    const base = { source: "<p>Hi</p>", theme: "light" as const, nonce: "n-seam", measureHeight: true };

    it("takes the message's own type and colours and insets the page only by the paint gutter", () => {
      const doc = buildSandboxedHtmlDocument({ ...base, presentation: "seamless" });
      expect(doc).toContain("color: var(--foreground)");
      expect(doc).toContain("font-family: var(--font-sans)");
      expect(doc).toContain("font-size: var(--font-size-base)");
      expect(doc).toContain(":where(body) { display: flow-root; margin: 0; padding: 5px; }");
      expect(doc).toContain(":where(a) { color: var(--link); }");
      expect(doc).toContain("background: transparent");
      expect(doc).not.toContain("padding: 12px");
    });

    it("shows a scrollbar of its own only once the page is taller than the cap", () => {
      const seamless = buildSandboxedHtmlDocument({ ...base, presentation: "seamless" });
      expect(seamless).toContain(":where(html) { overflow-y: hidden; }");
      expect(seamless).toContain(`h > ${HTML_SEAMLESS_MAX_HEIGHT} ? "auto" : "hidden"`);
      const card = buildSandboxedHtmlDocument(base);
      expect(card).not.toContain("overflow-y");
    });

    it("keeps a card and the attachment panel's spacing and type", () => {
      const card = buildSandboxedHtmlDocument(base);
      expect(card).toContain(":where(body) { display: flow-root; margin: 0; padding: 12px; }");
      const panel = buildSandboxedHtmlDocument({ ...base, measureHeight: false });
      expect(panel).toContain(":where(body) { margin: 0; padding: 16px; }");
      expect(panel).not.toContain("padding: 5px");
      for (const doc of [card, panel]) {
        const rule = themeCssOf(doc).find(line => line.startsWith(":where(html, body)")) ?? "";
        expect(rule).toContain("font-family:");
        expect(rule).toContain("line-height: 1.5");
      }
    });

    // The expanded view of an automatic preview is the same page the message shows, larger: a page written for the
    // app's theme (`var(--foreground)` and friends) has to stay readable there (docs/specs/html-annotations.md H14).
    it("takes the same colours in the panel, where the expanded view of an automatic preview fills the window", () => {
      for (const theme of ["light", "dark"] as const) {
        const doc = buildSandboxedHtmlDocument({ ...base, theme, measureHeight: false, presentation: "seamless" });
        expect(doc).toContain(`<meta name="color-scheme" content="${theme}">`);
        expect(doc).toContain(`:root { color-scheme: ${theme};`);
        expect(doc).toContain("color: var(--foreground)");
        expect(doc).toContain("background: transparent");
        expect(doc).toContain(":where(a) { color: var(--link); }");
        // A document that scrolls in the window: no paint gutter, no growing to its content, no height reports.
        expect(doc).toContain(":where(body) { margin: 0; padding: 16px; }");
        expect(doc).not.toContain("padding: 5px");
        expect(doc).not.toContain("overflow-y");
        expect(doc).not.toContain("flow-root");
        expect(doc).not.toContain("ah-html-height");
        // It has no paper, so no canvas to report.
        expect(doc).not.toContain("ah-html-canvas");
      }
    });

    it("clamps what the page reports to its own limits", () => {
      const msg = (height: number) => ({ type: "ah-html-height", nonce: "ok", height });
      expect(parseSandboxMessage(msg(9999), "ok", SEAMLESS_HEIGHT_LIMITS)).toEqual({ type: "height", height: HTML_SEAMLESS_MAX_HEIGHT });
      expect(parseSandboxMessage(msg(3), "ok", SEAMLESS_HEIGHT_LIMITS)).toEqual({ type: "height", height: HTML_SEAMLESS_MIN_HEIGHT });
      expect(parseSandboxMessage(msg(700.2), "ok", SEAMLESS_HEIGHT_LIMITS)).toEqual({ type: "height", height: 701 });
      // A card is clamped as before.
      expect(parseSandboxMessage(msg(700), "ok")).toEqual({ type: "height", height: HTML_INLINE_MAX_HEIGHT });
      expect(clampInlineHeight(Number.NaN, SEAMLESS_HEIGHT_LIMITS)).toBe(HTML_INLINE_DEFAULT_HEIGHT);
    });
  });

  // A report written for a browser sets its backgrounds and leaves the text to the browser's black. The window's theme
  // must not turn that text light, and a page that brings a scheme of its own must get the browser's matching defaults.
  describe("a page drawn the way it was written", () => {
    const base = { source: "<p>Hi</p>", nonce: "n-page" };
    const kinds = [
      ["the attachment panel", { measureHeight: false }],
      ["the card of a manual preview", { measureHeight: true }],
    ] as const;

    for (const theme of ["light", "dark"] as const) {
      for (const [name, options] of kinds) {
        it(`sets no scheme and no colour of its own in ${name}, in the ${theme} theme`, () => {
          const doc = buildSandboxedHtmlDocument({ ...base, ...options, theme });
          const css = themeCssOf(doc);
          expect(doc).not.toContain('<meta name="color-scheme"');
          expect(css.join("\n")).not.toContain("color-scheme");
          // Neither text, link nor background colour is chosen for the page.
          expect(css.find(line => line.startsWith(":where(html, body)")) ?? "").not.toMatch(/\b(?:background|color):/);
          expect(css.some(line => line.startsWith(":where(a)"))).toBe(false);
          expect(css.every(line => !/\b(?:background|color):/.test(line.replace(/--[\w-]+:[^;]*;/g, "")))).toBe(true);
        });
      }
    }

    it("still publishes the theme as variables and names it on the root, for a page that asks for it", () => {
      const dark = buildSandboxedHtmlDocument({ ...base, measureHeight: false, theme: "dark" });
      expect(dark).toContain("--ah-text: rgba(255,255,255,0.92)");
      expect(dark).toContain("--foreground:");
      expect(dark).toContain('<html data-theme="dark">');
      expect(dark).toContain('setAttribute("data-theme", "dark")');
    });

    it("leaves the window's scheme to a seamless page, which sits in the message like text", () => {
      const seamless = buildSandboxedHtmlDocument({ ...base, measureHeight: true, presentation: "seamless", theme: "dark" });
      expect(seamless).toContain('<meta name="color-scheme" content="dark">');
      expect(seamless).toContain(":root { color-scheme: dark;");
      expect(seamless).toContain("color: var(--foreground)");
    });
  });

  // A page on paper tells the host the canvas its own colour scheme gives it, so the host can back the frame with it:
  // a frame in a transparent window gets no canvas painted by the browser (docs/specs/html-annotations.md H13).
  describe("the canvas a page reports", () => {
    const base = { source: "<p>Hi</p>", theme: "dark" as const, nonce: "n-canvas" };

    it("accepts the colour a browser serialises and writes the numbers out again", () => {
      expect(parseCanvasColor("rgb(30, 30, 30)")).toBe("rgb(30, 30, 30)");
      expect(parseCanvasColor("  rgb(255, 255, 255) ")).toBe("rgb(255, 255, 255)");
      expect(parseCanvasColor("rgb(007, 0, 0)")).toBe("rgb(7, 0, 0)");
    });

    it("refuses everything else, since the value ends up in the host's own style", () => {
      for (const value of [
        "", "#fff", "red", "Canvas", "rgb(256, 0, 0)", "rgb(1000, 0, 0)", "rgb(0,0,0)", "rgba(0, 0, 0, 0.5)",
        "rgb(1, 2, 3) url(https://example.com/x.png)", "rgb(1, 2, 3); position: fixed", "url(https://example.com/x.png)",
      ]) {
        expect(parseCanvasColor(value), JSON.stringify(value)).toBeNull();
      }
    });

    it("is a message of the page's own render and nothing else", () => {
      const message = (color: unknown, nonce = "ok") => ({ type: "ah-html-canvas", nonce, color });
      expect(parseSandboxMessage(message("rgb(30, 30, 30)"), "ok")).toEqual({ type: "canvas", color: "rgb(30, 30, 30)" });
      expect(parseSandboxMessage(message("rgb(30, 30, 30)", "wrong"), "ok")).toBeNull();
      expect(parseSandboxMessage(message("#1e1e1e"), "ok")).toBeNull();
      expect(parseSandboxMessage(message(30), "ok")).toBeNull();
      expect(parseSandboxMessage({ type: "ah-html-canvas", nonce: "ok" }, "ok")).toBeNull();
    });

    it("is reported by the attachment panel and a card, and not by a seamless page, which has no paper", () => {
      const panel = buildSandboxedHtmlDocument({ ...base, measureHeight: false });
      const card = buildSandboxedHtmlDocument({ ...base, measureHeight: true });
      const seamless = buildSandboxedHtmlDocument({ ...base, measureHeight: true, presentation: "seamless" });
      for (const doc of [panel, card]) expect(doc).toContain("ah-html-canvas");
      expect(seamless).not.toContain("ah-html-canvas");
      expect(seamless).not.toContain("Canvas");
    });

    /** Runs the bridge of a document against a stand-in page and returns what the page said to the host. */
    function runBridge(doc: string, page: { readyState: "loading" | "complete"; canvas: string }) {
      const script = /<script data-ah-sandbox-bridge>([\s\S]*?)<\/script>/.exec(doc)?.[1];
      expect(script, "the document carries its bridge").toBeTruthy();
      const said: unknown[] = [];
      const documentListeners: Array<() => void> = [];
      const schemeListeners: Array<() => void> = [];
      const probe = { style: { set: {} as Record<string, string[]>, setProperty(name: string, value: string, priority: string) { this.set[name] = [value, priority]; } } };
      const root = { children: [] as unknown[], setAttribute() {}, appendChild(child: unknown) { this.children.push(child); }, removeChild(child: unknown) { this.children = this.children.filter(c => c !== child); } };
      const fakeDocument = {
        readyState: page.readyState,
        documentElement: root,
        createElement: () => probe,
        addEventListener: (type: string, listener: () => void) => { if (type === "DOMContentLoaded") documentListeners.push(listener); },
      };
      const fakeWindow = {
        parent: { postMessage: (message: unknown) => { said.push(message); } },
        getComputedStyle: () => ({ color: page.canvas }),
        matchMedia: () => ({ addEventListener: (_type: string, listener: () => void) => { schemeListeners.push(listener); } }),
        addEventListener: () => {},
        setTimeout: () => 0,
      };
      new Function("window", "document", script as string)(fakeWindow, fakeDocument);
      return {
        said,
        probe,
        root,
        parsed: () => { for (const listener of documentListeners.splice(0)) listener(); },
        schemeChanged: () => { for (const listener of schemeListeners) listener(); },
      };
    }

    for (const [name, measureHeight] of [["the attachment panel", false], ["a card", true]] as const) {
      it(`has ${name} tell the canvas of its scheme once it is parsed, and again when the window's scheme changes it`, () => {
        const page = { readyState: "loading" as const, canvas: "rgb(255, 255, 255)" };
        const bridge = runBridge(buildSandboxedHtmlDocument({ ...base, measureHeight }), page);
        expect(bridge.said).toEqual([]);

        bridge.parsed();
        expect(bridge.said).toEqual([{ type: "ah-html-canvas", nonce: "n-canvas", color: "rgb(255, 255, 255)" }]);
        // The probe asks for `Canvas` in a way the page's own rules cannot recolour, and leaves nothing behind.
        expect(bridge.probe.style.set.color).toEqual(["Canvas", "important"]);
        expect(bridge.probe.style.set.display).toEqual(["none", "important"]);
        expect(bridge.root.children).toEqual([]);

        // The same canvas is not said twice; another one is.
        bridge.schemeChanged();
        expect(bridge.said).toHaveLength(1);
        page.canvas = "rgb(30, 30, 30)";
        bridge.schemeChanged();
        expect(bridge.said).toHaveLength(2);
        expect(bridge.said[1]).toEqual({ type: "ah-html-canvas", nonce: "n-canvas", color: "rgb(30, 30, 30)" });
      });
    }

    it("tells it at once when the page is parsed by the time the bridge runs", () => {
      const bridge = runBridge(buildSandboxedHtmlDocument({ ...base, measureHeight: false }), { readyState: "complete", canvas: "rgb(30, 30, 30)" });
      expect(bridge.said).toEqual([{ type: "ah-html-canvas", nonce: "n-canvas", color: "rgb(30, 30, 30)" }]);
    });
  });

  describe("remembered heights", () => {
    it("recalls the height of the same source and forgets the oldest sources first", () => {
      const key = sourceHeightKey("<p>remembered</p>");
      expect(key).toBe(sourceHeightKey("<p>remembered</p>"));
      expect(key).not.toBe(sourceHeightKey("<p>remembered!</p>"));
      expect(recallInlineHeight(key)).toBeUndefined();
      rememberInlineHeight(key, 420);
      expect(recallInlineHeight(key)).toBe(420);
      rememberInlineHeight(key, 480);
      expect(recallInlineHeight(key)).toBe(480);
      for (let i = 0; i < 80; i += 1) rememberInlineHeight(sourceHeightKey(`<p>filler ${i}</p>`), 100 + i);
      expect(recallInlineHeight(key)).toBeUndefined();
      expect(recallInlineHeight(sourceHeightKey("<p>filler 79</p>"))).toBe(179);
    });
  });

  it("uses the custom protocol URL when registration succeeds and falls back to data URL otherwise", async () => {
    const ok = await registerSandboxUrl(
      "<h1>Hi</h1>",
      async () => "tok-42",
      (token, scheme) => `${scheme}://localhost/${token}`,
    );
    expect(ok).toEqual({ url: `${HTML_SANDBOX_SCHEME}://localhost/tok-42`, token: "tok-42" });

    const fallback = await registerSandboxUrl(
      "<h1>Hi</h1>",
      async () => { throw new Error("not in tauri"); },
      (token, scheme) => `${scheme}://localhost/${token}`,
    );
    expect(fallback.token).toBeNull();
    expect(fallback.url.startsWith(HTML_SANDBOX_DATA_PREFIX)).toBe(true);
  });
});
