import { afterEach, beforeAll, describe, expect, it, vi } from "vitest";
import { createCascade } from "../views/popup/cssCascade.testkit";

// Vitest hands CSS imports an empty string, so the sources are read from disk.
const FILES = {
  base: "src/styles/base.css",
  workspace: "src/views/popup/workspace.css",
  popup: "src/views/popup/popup.css",
  settings: "src/views/settings/settings.css",
  mini: "src/views/popup/InboxMiniView.vue",
  capsule: "src/views/AwayCapsuleView.vue",
  newTask: "src/views/newtask/newtask.css",
  fork: "src/views/ForkTaskView.vue",
  interact: "src/views/console/InteractSlot.vue",
  sidebar: "src/views/console/Sidebar.vue",
} as const;
const src: Record<keyof typeof FILES, string> = {
  base: "", workspace: "", popup: "", settings: "", mini: "", capsule: "", newTask: "", fork: "", interact: "", sidebar: "",
};
afterEach(() => { document.body.innerHTML = ""; });
beforeAll(async () => {
  const { readFileSync } = await vi.importActual<{ readFileSync(path: string, encoding: "utf8"): string }>("node:fs");
  for (const key of Object.keys(FILES) as (keyof typeof FILES)[]) src[key] = readFileSync(FILES[key], "utf8");
});

/** The declarations of the rule that opens with `selector`. */
function ruleOf(css: string, selector: string): string {
  const start = css.indexOf(`${selector} {`);
  expect(start, `${selector} is in the stylesheet`).toBeGreaterThanOrEqual(0);
  return css.slice(start, css.indexOf("}", start));
}

const FACE = /background(-color)?:\s*var\(--ws-group\)/;
const DEPTH = /box-shadow:\s*var\(--ws-depth\)/;

describe("a text field of the workspace windows", () => {
  it("is a card of the same kind as the options beside it, on both the light and the dark paper", () => {
    // The card of the options is the recipe that every field copies.
    const options = ruleOf(src.workspace, ".inbox-workspace .options");
    expect(options).toMatch(FACE);
    expect(options).toMatch(DEPTH);

    const fields = [
      [src.workspace, ".inbox-workspace .answer-composer .input-wrap"],
      [src.newTask, ".nt-select, .nt-input, .nt-mark-toggle"],
      [src.fork, ".ft-input"],
      [src.interact, ".composer"],
    ] as const;
    for (const [css, selector] of fields) {
      const rule = ruleOf(css, selector);
      expect(rule, selector).toMatch(FACE);
      expect(rule, selector).toMatch(DEPTH);
      // Neither the sunken well nor an outline of its own, which made a field a different thing from the cards around it.
      expect(rule, selector).not.toContain("inset");
      expect(rule, selector).not.toContain("--ws-soft");
      expect(rule, selector).not.toMatch(/border:\s*[\d.]+px solid (?!transparent)/);
    }
  });
});

describe("the focus of the message box of the Agent window", () => {
  it("is shown by the card around the text, not by a second ring of the text inside it", () => {
    const text = ruleOf(src.interact, ".composer-input:focus,\n.composer-input:focus-visible");
    expect(text).toContain("box-shadow: none");
    expect(ruleOf(src.interact, ".composer:focus-within")).toContain("border-color:");
  });
});

describe("the attachment and microphone buttons of the message boxes", () => {
  it("aligns the Agent window attachment button with the text and the bottom inset", () => {
    expect(ruleOf(src.interact, ".composer-attach")).toContain("margin-left: -6px");
  });

  it("scopes every popup image and microphone button selector to a composer", () => {
    const selectors = [...src.popup.replace(/\/\*[\s\S]*?\*\//g, "").matchAll(/([^{}]+)\{/g)]
      .flatMap(([, group]) => group.split(",").map(selector => selector.trim()))
      .filter(selector => /\.(?:img-btn|mic-btn)\b/.test(selector));
    expect(selectors.length).toBeGreaterThan(0);
    for (const selector of selectors) {
      expect(selector).toMatch(/^\.(?:input-wrap|answer-composer)(?:\.[\w-]+)*\s+\.(?:img-btn|mic-btn)\b/);
    }
  });
});

describe("the state dot on a session's tile", () => {
  it("paints idle with a solid colour that the tile cannot show through", () => {
    const idle = ruleOf(src.sidebar, ".sess-status-dot.idle");
    expect(idle).toMatch(/background:\s*#[0-9a-f]{6};/i);
    expect(idle).not.toContain("--text-");
    expect(idle).not.toContain("rgba");
  });
});

describe("popup keyboard focus rings when base.css loads before popup.css", () => {
  it("preserves var(--focus-ring) on elevated popup buttons", () => {
    const cascade = createCascade(`${src.base}\n${src.popup}`, { ":focus-visible": ".is-focus-visible" });
    document.body.innerHTML = `
      <button class="todo-toggle is-focus-visible" type="button"></button>
      <button class="sh-return-capsule is-focus-visible" type="button"></button>`;
    const todoShadow = cascade(document.querySelector(".todo-toggle")!, "box-shadow") ?? "";
    const capsuleShadow = cascade(document.querySelector(".sh-return-capsule")!, "box-shadow") ?? "";
    expect(todoShadow).toContain("var(--focus-ring)");
    expect(todoShadow).toContain("var(--clickable-shadow)");
    expect(capsuleShadow).toContain("var(--focus-ring)");
    expect(capsuleShadow).toContain("0 6px 22px");
  });
});

describe("Setup iOS agent guidance spacer and transparent macOS overlay surfaces", () => {
  it("right-aligns the Copy button in IosAgentBox even when mounted outside .ios-card", () => {
    const cascade = createCascade(src.settings);
    document.body.innerHTML = `
      <div class="ios-agent">
        <div class="ios-agent-head">
          <span class="ios-agent-text">Prompt</span>
          <span class="spacer"></span>
          <button class="btn" type="button">Copy</button>
        </div>
      </div>`;
    expect(cascade(document.querySelector(".ios-agent-head .spacer")!, "flex")).toBe("1 1 auto");
  });

  it("keeps popup-mini and away-capsule #app backgrounds transparent under .material-solid", () => {
    const miniStyle = src.mini.match(/<style[^>]*>([\s\S]*?)<\/style>/)?.[1] ?? "";
    const capsuleStyle = src.capsule.match(/<style>([\s\S]*?)<\/style>/)?.[1] ?? "";
    expect(miniStyle).toMatch(/:global\(html\.macos\.mini-window #app\)[^}]*background:\s*transparent\s*!important/);
    expect(capsuleStyle).toMatch(/html\.capsule-window #app\s*\{[^}]*background:\s*transparent\s*!important/);

    const miniCss = miniStyle.replace(/:global\(([^)]+)\)/g, "$1");
    for (const [label, css, cls] of [
      ["popup-mini", `${src.base}\n${miniCss}`, "macos mini-window material-solid"],
      ["away-capsule", `${src.base}\n${capsuleStyle}`, "macos capsule-window material-solid"],
    ] as const) {
      document.documentElement.className = cls;
      document.body.innerHTML = '<div id="app"></div>';
      const cascade = createCascade(css);
      expect(cascade(document.getElementById("app")!, "background"), label).toMatch(/^transparent/);
      document.documentElement.className = "";
    }
  });
});
