// @vitest-environment node
import { describe, expect, it } from "vitest";
import { buildFindBootstrap, parseFindSandboxMessage } from "./htmlFind";

describe("htmlFind bootstrap", () => {
  it("binds the nonce and theme in a closure and never closes its script element early", () => {
    const code = buildFindBootstrap("abc123", "dark");
    expect(code).toContain('nonce: "abc123"');
    expect(code).toContain('theme: "dark"');
    expect(buildFindBootstrap("abc123", "dark", true)).toContain("mac: true");
    expect(buildFindBootstrap("abc123", "dark", false)).toContain("mac: false");
    expect(code.startsWith("(function () {")).toBe(true);
    // The runtime is inlined into a <script> element: these sequences would end or re-enter it.
    expect(code).not.toMatch(/<\/script|<script|<!--/i);
    expect(() => new Function(code)).not.toThrow();
  });
});

describe("parseFindSandboxMessage", () => {
  const nonce = "n1";

  it("only trusts messages carrying the render's nonce", () => {
    expect(parseFindSandboxMessage({ type: "ah-html-find-ready", nonce: "other" }, nonce)).toBeNull();
    expect(parseFindSandboxMessage({ type: "ah-html-find-ready" }, nonce)).toBeNull();
    expect(parseFindSandboxMessage({ type: "ah-html-find-ready", nonce }, "")).toBeNull();
    expect(parseFindSandboxMessage(null, nonce)).toBeNull();
    expect(parseFindSandboxMessage("ah-html-find-ready", nonce)).toBeNull();
    expect(parseFindSandboxMessage({ type: "ah-html-find-ready", nonce }, nonce)).toEqual({ type: "findReady" });
  });

  it("accepts consistent result counts and refuses impossible ones", () => {
    const result = (total: unknown, current: unknown, seq: unknown = 3) =>
      parseFindSandboxMessage({ type: "ah-html-find-result", nonce, seq, total, current }, nonce);
    expect(result(5, 2)).toEqual({ type: "findResult", seq: 3, total: 5, current: 2 });
    expect(result(0, -1)).toEqual({ type: "findResult", seq: 3, total: 0, current: -1 });
    // Hits can be shown with none of them current.
    expect(result(5, -1)).toEqual({ type: "findResult", seq: 3, total: 5, current: -1 });
    expect(result(5, 5)).toBeNull();
    expect(result(5, -2)).toBeNull();
    expect(result(0, 0)).toBeNull();
    expect(result(2.5, 1)).toBeNull();
    expect(result(-1, -1)).toBeNull();
    expect(result(2_000_000, 0)).toBeNull();
    expect(result("5", 0)).toBeNull();
    expect(result(1, 0, -1)).toBeNull();
    expect(result(1, 0, "x")).toBeNull();
  });

  it("carries where the current hit sits, and drops a box it cannot trust without losing the counts", () => {
    const result = (rect: unknown, current: unknown = 1) =>
      parseFindSandboxMessage({ type: "ah-html-find-result", nonce, seq: 3, total: 4, current, rect }, nonce);
    expect(result({ top: 12.5, left: -3, width: 60, height: 20 })).toEqual({
      type: "findResult", seq: 3, total: 4, current: 1, rect: { top: 12.5, left: -3, width: 60, height: 20 },
    });
    const bare = { type: "findResult", seq: 3, total: 4, current: 1 };
    expect(result(undefined)).toEqual(bare);
    expect(result("box")).toEqual(bare);
    expect(result({ top: 1, left: 1, width: 60 })).toEqual(bare);
    expect(result({ top: Number.NaN, left: 1, width: 1, height: 1 })).toEqual(bare);
    expect(result({ top: 1, left: 1, width: -5, height: 1 })).toEqual(bare);
    expect(result({ top: 5_000_000, left: 1, width: 1, height: 1 })).toEqual(bare);
    expect(result({ top: "1", left: 1, width: 1, height: 1 })).toEqual(bare);
    // No current hit, nothing to place.
    expect(result({ top: 1, left: 1, width: 1, height: 1 }, -1)).toEqual({ ...bare, current: -1 });
  });

  it("bounds the selection text the document can hand over", () => {
    const parsed = parseFindSandboxMessage({ type: "ah-html-find-selection", nonce, text: "x".repeat(500) }, nonce);
    expect(parsed).toEqual({ type: "findSelection", text: "x".repeat(200) });
    expect(parseFindSandboxMessage({ type: "ah-html-find-selection", nonce, text: 5 }, nonce)).toBeNull();
  });

  it("passes only the find shortcut keys, with strict modifier flags", () => {
    const key = (value: unknown, extra: Record<string, unknown> = {}) =>
      parseFindSandboxMessage({ type: "ah-html-find-key", nonce, key: value, ...extra }, nonce);
    expect(key("f", { metaKey: true })).toEqual({
      type: "findKey",
      key: { key: "f", metaKey: true, ctrlKey: false, shiftKey: false, altKey: false },
    });
    expect(key("g", { ctrlKey: true, shiftKey: true })).toEqual({
      type: "findKey",
      key: { key: "g", metaKey: false, ctrlKey: true, shiftKey: true, altKey: false },
    });
    expect(key("Escape")).toMatchObject({ type: "findKey", key: { key: "Escape" } });
    expect(key("w", { metaKey: true })).toBeNull();
    expect(key("Enter")).toBeNull();
    expect(key("f", { metaKey: "yes" })).toMatchObject({ key: { metaKey: false } });
  });

  it("ignores message types it does not know", () => {
    expect(parseFindSandboxMessage({ type: "ah-html-find", nonce }, nonce)).toBeNull();
    expect(parseFindSandboxMessage({ type: "ah-html-height", nonce, height: 100 }, nonce)).toBeNull();
  });
});
