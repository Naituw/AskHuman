import { describe, expect, it } from "vitest";
import { nativeTitleNote } from "./sessionTitleNative";

const on = { syncNative: true, tracking: true };

describe("the line about an Agent's own interface", () => {
  it("says a live Agent updates at once and an Agent without a channel only follows in AskHuman", () => {
    expect(nativeTitleNote("cursor", "live", on)).toBe("live");
    expect(nativeTitleNote("antigravity", "live", on)).toBe("live");
    expect(nativeTitleNote("grok", "live", on)).toBe("live");
    expect(nativeTitleNote("grok", "none", on)).toBe("none");
    expect(nativeTitleNote("pi", "none", on)).toBe("none");
    expect(nativeTitleNote("pi", "live", on)).toBe("livePi");
    expect(nativeTitleNote("pi", "live", { syncNative: false, tracking: true })).toBeNull();
  });

  it("names the connected host as what DeepSeek Harness takes a title through", () => {
    expect(nativeTitleNote("dsh", "live", on)).toBe("liveDsh");
    expect(nativeTitleNote("dsh", "live", { syncNative: false, tracking: true })).toBeNull();
  });

  it("tells when a title that is taken up later shows, per Agent", () => {
    expect(nativeTitleNote("codex", "live", on)).toBe("codex");
    expect(nativeTitleNote("claude", "later", on)).toBe("laterClaude");
    expect(nativeTitleNote("cursor", "later", on)).toBe("later");
  });

  it("warns that Claude Code needs lifecycle tracking, since its hook is how a title reaches it", () => {
    expect(nativeTitleNote("claude", "later", { syncNative: true, tracking: false })).toBe("claudeNeedsTracking");
    // Tracking is irrelevant to the Agents that do not take the title from a hook.
    expect(nativeTitleNote("codex", "live", { syncNative: true, tracking: false })).toBe("codex");
    expect(nativeTitleNote("cursor", "live", { syncNative: true, tracking: false })).toBe("live");
  });

  it("says nothing while the Agent's interface is not written to", () => {
    for (const level of ["live", "later", "none"] as const) {
      expect(nativeTitleNote("claude", level, { syncNative: false, tracking: true })).toBeNull();
    }
  });
});
