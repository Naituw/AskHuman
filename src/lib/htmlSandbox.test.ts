// @vitest-environment node
import { describe, expect, it } from "vitest";
import {
  buildSandboxedHtmlDocument,
  clampInlineHeight,
  HTML_INLINE_MAX_HEIGHT,
  HTML_INLINE_MIN_HEIGHT,
  HTML_SANDBOX_CSP,
  HTML_SANDBOX_DATA_PREFIX,
  HTML_SANDBOX_SCHEME,
  isAllowedExternalHref,
  parseHtmlFenceMode,
  parseSandboxMessage,
  registerSandboxUrl,
} from "./htmlSandbox";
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
