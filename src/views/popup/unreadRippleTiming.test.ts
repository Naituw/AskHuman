// @vitest-environment node
import { describe, expect, it } from "vitest";
import css from "./UnreadRipple.vue?raw";
import { rippleRadius } from "./unreadRipple";

describe("accepted unread ripple", () => {
  it("covers the farthest row corner at any Sidebar width", () => {
    expect(rippleRadius(224, 57, 11, 18)).toBeCloseTo(Math.hypot(213, 39) * 1.05);
    expect(rippleRadius(320, 74, 11, 18)).toBeCloseTo(Math.hypot(309, 56) * 1.05);
  });

  it("keeps the original expansion curve, overlapping linear fade and one-second rest", () => {
    expect(css).toContain("3300ms cubic-bezier(.684, 0, .74, 0) infinite");
    expect(css).toContain("ripple-expand var(--expand)");
    expect(css).toContain("ripple-fade 3300ms linear infinite");
    const timestamps = (name: string) => {
      const frames = css.split("@keyframes " + name)[1].split("\n}")[0];
      return Array.from(frames.matchAll(/([\d.]+)%/g), match => Math.round(Number(match[1]) * 3300 / 100));
    };
    for (const name of ["ripple-expand", "ripple-sharp", "ripple-soft"]) {
      expect(timestamps(name)).toEqual([0, 2000, 3300]);
    }
    expect(timestamps("ripple-fade")).toEqual([0, 800, 2300, 3300]);
    expect(css).toMatch(/@keyframes ripple-fade[^@]*opacity: 1;[^@]*opacity: 0;/);
    expect(css).toContain("scale(var(--ripple-start))");
  });

  it("crossfades static textures to a 100px feather without animating paint properties", () => {
    expect(css).toContain("radial-gradient(");
    expect(css).toContain("calc(100% - 100px)");
    expect(css).toMatch(/@keyframes ripple-sharp[^@]*opacity: 1;[^@]*opacity: 0;/);
    expect(css).toMatch(/@keyframes ripple-soft[^@]*opacity: 0;[^@]*opacity: 1;/);
    expect(css).not.toContain("will-change");
    const frames = css.slice(css.indexOf("@keyframes"));
    expect(frames).not.toMatch(/background|gradient|filter/);
    expect(frames).toContain("scale(1)");
  });
});
