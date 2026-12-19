import { flushPromises } from "@vue/test-utils";
import { describe, expect, it, vi } from "vitest";
import { secondaryViewLoader } from "./SecondaryApp.vue";
import popupHtml from "./index.html?raw";
import secondaryHtml from "./secondary.html?raw";

const ready = vi.hoisted(() => {
  function gate() {
    let finish!: () => void;
    const promise = new Promise<void>(resolve => { finish = resolve; });
    return { finish, start: vi.fn(() => promise) };
  }
  return { view: gate(), locale: gate() };
});

vi.mock("./i18n", async original => ({
  ...await original<typeof import("./i18n")>(),
  ensureLocaleReady: ready.locale.start,
}));
vi.mock("@tauri-apps/api/event", () => ({ listen: async () => () => {} }));
vi.mock("./views/HistoryView.vue", async () => {
  await ready.view.start();
  return { default: { template: "<main>History</main>" } };
});

describe("secondary windows", () => {
  it("uses the same initial material styles and inline script as the popup", () => {
    const firstFrame = (html: string) => html.slice(html.indexOf("<style>"), html.indexOf("</head>"));
    expect(firstFrame(secondaryHtml)).toBe(firstFrame(popupHtml));
  });

  it("only routes secondary views", () => {
    for (const view of ["history", "settings", "agents", "todos", "newtask", "forktask", "interject",
      "setup", "popup-mini", "popup-flight", "away-capsule"]) {
      expect(secondaryViewLoader(view)).toBeTypeOf("function");
    }
    expect(secondaryViewLoader("popup")).toBeUndefined();
    expect(secondaryViewLoader("popup-inbox")).toBeUndefined();
  });

  it("starts the view and locale together and mounts only when both are ready", async () => {
    history.replaceState(null, "", "/secondary.html?view=history&lang=zh");
    document.body.innerHTML = '<div id="app"></div>';
    await import("./secondary");
    await flushPromises();
    expect(ready.view.start).toHaveBeenCalledOnce();
    expect(ready.locale.start).toHaveBeenCalledWith("history", "zh");
    ready.view.finish();
    await vi.dynamicImportSettled();
    expect(document.querySelector("[data-v-app]")).toBeNull();
    ready.locale.finish();
    await flushPromises();
    expect(document.querySelector("#app main")?.textContent).toBe("History");
  });
});
