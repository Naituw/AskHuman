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

  it("injects the find runtime only on request, ahead of author scripts and behind the bridge", () => {
    const options = {
      source: "<!doctype html><html><head><script>alert(1)</script></head><body><p>Hi</p></body></html>",
      theme: "light" as const,
      nonce: "nonce-find",
      measureHeight: false,
    };
    const plain = buildSandboxedHtmlDocument(options);
    expect(plain).not.toContain("data-ah-sandbox-find");
    expect(plain).not.toContain("ah-html-find");

    const doc = buildSandboxedHtmlDocument({ ...options, enableFind: true });
    const bridgeIdx = doc.indexOf("data-ah-sandbox-bridge");
    const findIdx = doc.indexOf("data-ah-sandbox-find");
    expect(findIdx).toBeGreaterThan(bridgeIdx);
    expect(doc.indexOf("<script>alert(1)</script>")).toBeGreaterThan(findIdx);
    const bootstrap = buildFindBootstrap("nonce-find", "light");
    const start = doc.indexOf(bootstrap);
    expect(start).toBeGreaterThan(findIdx);
    expect(doc.slice(start + bootstrap.length, start + bootstrap.length + "</script>".length)).toBe("</script>");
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

    it("tells the host when the pointer comes and goes, which a page with a frame of its own never needs to", () => {
      const seamless = buildSandboxedHtmlDocument({ ...base, presentation: "seamless" });
      expect(seamless).toContain('type: "ah-html-pointer"');
      expect(seamless).toContain('addEventListener("mouseenter"');
      expect(seamless).toContain('addEventListener("mouseleave"');
      expect(buildSandboxedHtmlDocument(base)).not.toContain("ah-html-pointer");
      expect(buildSandboxedHtmlDocument({ ...base, measureHeight: false, presentation: "seamless" })).not.toContain("ah-html-pointer");
    });

    it("reads a pointer report only from the page that holds the nonce", () => {
      expect(parseSandboxMessage({ type: "ah-html-pointer", nonce: "ok", inside: true }, "ok")).toEqual({ type: "pointer", inside: true });
      expect(parseSandboxMessage({ type: "ah-html-pointer", nonce: "ok", inside: false }, "ok")).toEqual({ type: "pointer", inside: false });
      expect(parseSandboxMessage({ type: "ah-html-pointer", nonce: "other", inside: true }, "ok")).toBeNull();
      expect(parseSandboxMessage({ type: "ah-html-pointer", nonce: "ok", inside: "yes" }, "ok")).toBeNull();
      expect(parseSandboxMessage({ type: "ah-html-pointer", nonce: "ok" }, "ok")).toBeNull();
    });

    it("leaves a card and the attachment panel looking as they always did", () => {
      const card = buildSandboxedHtmlDocument(base);
      expect(card).toContain(":where(body) { display: flow-root; margin: 0; padding: 12px; }");
      expect(card).toContain("color: var(--ah-text)");
      expect(card).toContain(":where(a) { color: var(--ah-accent); }");
      const panel = buildSandboxedHtmlDocument({ ...base, measureHeight: false, presentation: "seamless" });
      expect(panel).toContain(":where(body) { margin: 0; padding: 16px; }");
      expect(panel).not.toContain("padding: 5px");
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
