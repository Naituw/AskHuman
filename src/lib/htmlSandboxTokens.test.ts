import { afterEach, describe, expect, it } from "vitest";
import {
  isSafeTokenValue,
  paintedSurface,
  parseComputedColor,
  readHostSandboxTokens,
  sandboxTokenDeclarations,
} from "./htmlSandboxTokens";

function anchor(styles: Record<string, string> = {}, className = "markdown-body"): HTMLElement {
  const el = document.createElement("div");
  el.className = className;
  for (const [name, value] of Object.entries(styles)) el.style.setProperty(name, value);
  document.body.append(el);
  return el;
}

describe("htmlSandboxTokens", () => {
  afterEach(() => {
    document.body.innerHTML = "";
  });

  it("publishes the variable names a page written for another agent host expects", () => {
    const css = sandboxTokenDeclarations("light");
    for (const name of [
      "--background", "--foreground", "--card", "--card-foreground", "--popover", "--primary", "--primary-foreground",
      "--secondary", "--muted", "--muted-foreground", "--accent", "--destructive", "--border", "--input", "--ring",
      "--blue", "--orange", "--green", "--red", "--purple", "--yellow",
      "--viz-series-1", "--viz-series-2", "--viz-series-3", "--viz-series-4", "--viz-series-5", "--viz-series-6",
      "--font-sans", "--font-mono", "--font-size-base", "--radius", "--radius-sm", "--radius-lg",
    ]) {
      expect(css, name).toContain(`${name}:`);
    }
    expect(css.endsWith(";")).toBe(true);
  });

  it("keeps the solid colour in primary and uses accent for the soft highlight a page lays under a selected item", () => {
    const css = sandboxTokenDeclarations("light");
    expect(css).toContain("--primary: #0a84ff;");
    expect(css).toContain("--accent: color-mix(in srgb, #0a84ff 14%, transparent);");
  });

  it("gives the semantic colours a step that reads as text on the light surface and keeps the chart series vivid", () => {
    const light = sandboxTokenDeclarations("light");
    expect(light).toContain("--green: #1c9b41;");
    expect(light).toContain("--orange: #e25507;");
    expect(light).toContain("--red: #e02e2a;");
    expect(light).toContain("--viz-series-2: #ff9500;");
    expect(light).toContain("--viz-series-3: #34c759;");
    // Dark reads well with the vivid ones.
    const dark = sandboxTokenDeclarations("dark");
    expect(dark).toContain("--green: #30d158;");
    expect(dark).toContain("--viz-series-3: #30d158;");
  });

  it("reads the app's own colours where the page sits and keeps the theme's defaults for what it cannot read", () => {
    const body = anchor({ "--md-body": "#112233", "--md-link": "#445566" });
    body.style.fontSize = "15px";
    const tokens = readHostSandboxTokens(body, "light");
    expect(tokens.text).toBe("#112233");
    expect(tokens.link).toBe("#445566");
    expect(tokens.fontSize).toBe("15px");
    // Not set on the anchor: the static default of the theme.
    expect(tokens.bg).toBe("#f0f0f2");
    expect(tokens.purple).toBe("#af52de");
    const css = sandboxTokenDeclarations("light", tokens);
    expect(css).toContain("--foreground: #112233;");
    expect(css).toContain("--link: #445566;");
    expect(css).toContain("--font-size-base: 15px;");
  });

  it("takes the type scale of the message only; elsewhere the default stays", () => {
    const outside = anchor({}, "attachment-panel");
    outside.style.fontSize = "19px";
    expect(readHostSandboxTokens(outside, "light").fontSize).toBe("14px");
  });

  it("uses the defaults of the theme without an anchor", () => {
    expect(readHostSandboxTokens(null, "dark").bg).toBe("#1e1e1e");
    expect(readHostSandboxTokens(undefined, "light").bg).toBe("#f0f0f2");
    expect(sandboxTokenDeclarations("dark")).toContain("--background: #1e1e1e;");
  });

  describe("the surface behind a block", () => {
    function layer(parent: HTMLElement | null, background: string): HTMLElement {
      const el = document.createElement("div");
      el.style.backgroundColor = background;
      (parent ?? document.body).append(el);
      return el;
    }

    it("reads the colour forms an engine reports and the hex a token is written in", () => {
      // Channels of the srgb forms come out of a float scale, so they are compared to a thousandth.
      const rounded = (value: string): number[] | null => {
        const c = parseComputedColor(value);
        return c && [c.r, c.g, c.b, c.a].map(n => Math.round(n * 1000) / 1000);
      };
      expect(parseComputedColor("rgb(26, 27, 31)")).toEqual({ r: 26, g: 27, b: 31, a: 1 });
      expect(rounded("rgba(76, 195, 217, 0.09)")).toEqual([76, 195, 217, 0.09]);
      expect(rounded("rgb(76 195 217 / 9%)")).toEqual([76, 195, 217, 0.09]);
      expect(rounded("color(srgb 0.2 0.4 0.6 / 0.5)")).toEqual([51, 102, 153, 0.5]);
      expect(rounded("color(srgb 20% 40% 60%)")).toEqual([51, 102, 153, 1]);
      expect(parseComputedColor("transparent")).toEqual({ r: 0, g: 0, b: 0, a: 0 });
      expect(parseComputedColor("#1e1e1e")).toEqual({ r: 30, g: 30, b: 30, a: 1 });
      expect(parseComputedColor("#fff")).toEqual({ r: 255, g: 255, b: 255, a: 1 });
      expect(parseComputedColor("#00000066")).toEqual({ r: 0, g: 0, b: 0, a: 0.4 });
      // Out-of-range channels are clamped rather than trusted.
      expect(parseComputedColor("rgb(300 -4 0)")).toEqual({ r: 255, g: 0, b: 0, a: 1 });
    });

    it("gives null for what it does not read, so the layer counts as transparent", () => {
      for (const value of ["", "red", "oklch(0.5 0.1 200)", "color(display-p3 1 0 0)", "rgb(1 2)", "rgb(a b c)", "color-mix(in srgb, red 10%, blue)"]) {
        expect(parseComputedColor(value), value).toBeNull();
      }
    });

    it("is what the layers around the block paint, translucent washes laid over the nearest opaque one", () => {
      const paper = layer(null, "rgb(26, 27, 31)");
      const note = layer(paper, "rgba(76, 195, 217, 0.1)");
      const body = layer(note, "transparent");
      expect(paintedSurface(body, "#1e1e1e")).toBe("rgb(31 44 50)");
      // The opaque layer alone, and an opaque layer nearer than the paper hides everything below it.
      expect(paintedSurface(paper, "#1e1e1e")).toBe("rgb(26 27 31)");
      const card = layer(note, "rgb(40, 40, 44)");
      expect(paintedSurface(layer(card, "transparent"), "#1e1e1e")).toBe("rgb(40 40 44)");
    });

    it("lays translucent layers over the window colour when none of them is opaque, as in a window that shows through", () => {
      const tint = layer(null, "rgba(0, 0, 0, 0.4)");
      expect(paintedSurface(layer(tint, "transparent"), "#1e1e1e")).toBe("rgb(18 18 18)");
      // The window colour itself cannot be read: nothing to lay them on.
      expect(paintedSurface(layer(tint, "transparent"), "var(--nope)")).toBeNull();
    });

    it("is nothing when nothing around the block paints, so the window colour stays as written", () => {
      const bare = layer(null, "transparent");
      expect(paintedSurface(bare, "#1e1e1e")).toBeNull();
      const tokens = readHostSandboxTokens(bare, "dark");
      expect(tokens.surface).toBe("#1e1e1e");
      expect(sandboxTokenDeclarations("dark", tokens)).toContain("--background: #1e1e1e;");
    });

    it("fills --background and --popover with the surface, while --bg-derived tokens keep the window colour", () => {
      const paper = layer(null, "rgb(26, 27, 31)");
      const note = layer(paper, "rgba(76, 195, 217, 0.1)");
      const block = layer(note, "transparent");
      block.className = "markdown-body";
      const tokens = readHostSandboxTokens(block, "dark");
      expect(tokens.bg).toBe("#1e1e1e");
      expect(tokens.surface).toBe("rgb(31 44 50)");
      const css = sandboxTokenDeclarations("dark", tokens);
      expect(css).toContain("--background: rgb(31 44 50);");
      expect(css).toContain("--popover: rgb(31 44 50);");
    });
  });

  it("lets only a plain CSS value into the style of a document that runs an Agent's page", () => {
    for (const value of ["#fff", "rgba(0, 0, 0, 0.5)", "-apple-system, \"SF Pro Text\", sans-serif", "8px", "color-mix(in srgb, red 10%, transparent)"]) {
      expect(isSafeTokenValue(value), value).toBe(true);
    }
    for (const value of ["", " ", "red; } </style><script>alert(1)</script>", "a{b}", "x/*y", "url(\\2f)", "<b>", "a".repeat(401)]) {
      expect(isSafeTokenValue(value), value).toBe(false);
    }
    const hostile = anchor({ "--md-body": "red;} </style><script>alert(1)</script>" });
    expect(readHostSandboxTokens(hostile, "light").text).toBe("#303033");
  });
});
