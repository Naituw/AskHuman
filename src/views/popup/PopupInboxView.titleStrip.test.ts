import { afterEach, beforeEach, describe, expect, it } from "vitest";
import view from "../PopupInboxView.vue?raw";
import { createCascade, styleBlock } from "./cssCascade.testkit";

// The title strip is the 30px band at the top of the window that the traffic lights leave empty. On macOS it is part of the web
// content and the only place the window is grabbed to be moved, so two things about it must hold whatever the page is doing:
// it still moves the window while the page is disabled (the body and the list are inert then, and their drag regions with
// them), and a notice may take the Agent session title's place in it. Which rule wins depends on specificity, so the shared
// cascade helper resolves it, and the platform class is set the way the real document sets it.
const cascade = createCascade(styleBlock(view));

function windowOf(layout: "native" | "grid") {
  document.body.innerHTML = `
    <div class="inbox-root ${layout === "native" ? "inbox-native" : ""}">
      <main class="inbox-body"><header class="navbar"><div class="session-strip"></div></header></main>
      <div class="inbox-close-backdrop"></div>
      <div class="inbox-drag-shield"></div>
    </div>`;
  const pick = (selector: string) => document.querySelector(selector)!;
  return { body: pick(".inbox-body"), strip: pick(".session-strip"), backdrop: pick(".inbox-close-backdrop"), shield: pick(".inbox-drag-shield") };
}

beforeEach(() => { document.documentElement.classList.add("macos"); });
afterEach(() => { document.documentElement.classList.remove("macos"); document.body.innerHTML = ""; });

describe("the drag shield over the disabled page", () => {
  it("is a 30px strip across the top of the window on macOS, above the dialogs that disable the page", () => {
    const { shield, backdrop } = windowOf("grid");
    expect(cascade(shield, "display")).toBe("block");
    expect(cascade(shield, "position")).toBe("absolute");
    expect(cascade(shield, "top")).toBe("0");
    expect(cascade(shield, "height")).toBe("30px");
    expect(Number(cascade(shield, "z-index"))).toBeGreaterThan(Number(cascade(backdrop, "z-index")));
  });

  it("spans only the visible window on the pinned canvas, where the page can be wider than the window", () => {
    const { shield, backdrop } = windowOf("native");
    expect(cascade(shield, "left")).toBe("var(--inbox-visible-left)");
    expect(cascade(shield, "width")).toBe("var(--inbox-visible-width)");
    // The dialogs that disable the page use the very same extent, so the strip is exactly as wide as what it sits over.
    expect(cascade(backdrop, "left")).toBe(cascade(shield, "left"));
    expect(cascade(backdrop, "width")).toBe(cascade(shield, "width"));
  });

  it("does not exist elsewhere, where the native title bar moves the window", () => {
    document.documentElement.classList.remove("macos");
    for (const layout of ["grid", "native"] as const) {
      const { shield } = windowOf(layout);
      expect(cascade(shield, "display"), layout).toBe("none");
    }
  });
});

describe("the Agent session title while a notice is up", () => {
  it("fades out under a notice and is untouched without one", () => {
    const { body, strip } = windowOf("native");
    expect(cascade(strip, "opacity")).toBeUndefined();
    body.setAttribute("data-host-notice", "outdated");
    expect(cascade(strip, "opacity")).toBe("0");
  });
});
