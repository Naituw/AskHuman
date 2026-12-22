import { flushPromises } from "@vue/test-utils";
import { afterEach, describe, expect, it, vi } from "vitest";
import { prepareWindow, secondaryViewLoader, windowLiveSettings } from "./SecondaryApp.vue";
import { applyTheme } from "./lib/theme";
import popupHtml from "./index.html?raw";
import secondaryHtml from "./secondary.html?raw";

const tauriMocks = vi.hoisted(() => {
  const handlers = new Map<string, Array<(event: { payload: unknown }) => void>>();
  const listen = vi.fn(async (event: string, cb: (event: { payload: unknown }) => void) => {
    const list = handlers.get(event) ?? [];
    list.push(cb);
    handlers.set(event, list);
    return () => {
      const current = handlers.get(event);
      if (!current) return;
      const idx = current.indexOf(cb);
      if (idx >= 0) current.splice(idx, 1);
    };
  });
  return {
    handlers,
    listen,
    emit(event: string, payload: unknown) {
      for (const cb of [...(handlers.get(event) ?? [])]) cb({ payload });
    },
    reset() {
      handlers.clear();
      listen.mockClear();
    },
  };
});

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
vi.mock("@tauri-apps/api/event", () => ({ listen: tauriMocks.listen }));
vi.mock("./views/HistoryView.vue", async () => {
  await ready.view.start();
  return { default: { template: "<main>History</main>" } };
});

afterEach(() => {
  tauriMocks.reset();
  applyTheme("system");
  document.documentElement.lang = "";
});

describe("secondary windows", () => {
  it("uses the same initial material styles and inline script as the popup", () => {
    const firstFrame = (html: string) => html.slice(html.indexOf("<style>"), html.indexOf("</head>"));
    expect(firstFrame(secondaryHtml)).toBe(firstFrame(popupHtml));
  });

  it("only routes secondary views", () => {
    for (const view of ["history", "settings", "agents", "todos", "forktask", "interject",
      "setup", "popup-mini", "popup-flight", "popup-peek", "away-capsule"]) {
      expect(secondaryViewLoader(view)).toBeTypeOf("function");
    }
    expect(secondaryViewLoader("newtask")).toBeUndefined();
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

  it("applies URL theme and listens to settings-updated for development workbench windows", () => {
    prepareWindow("development", new URLSearchParams("view=development&lang=en&theme=dark"));
    expect(document.documentElement.classList.contains("theme-dark")).toBe(true);
    expect(tauriMocks.handlers.get("settings-updated")).toHaveLength(1);

    tauriMocks.emit("settings-updated", { theme: "light", language: "en" });
    expect(document.documentElement.classList.contains("theme-light")).toBe(true);
    expect(document.documentElement.classList.contains("theme-dark")).toBe(false);
    expect(document.documentElement.lang).toBe("en");
  });

  it("applies initial URL theme and captures early settings-updated for interject windows", () => {
    prepareWindow("interject", new URLSearchParams("view=interject&targetHost=mac-a&theme=dark"));
    expect(document.documentElement.classList.contains("theme-dark")).toBe(true);
    expect(windowLiveSettings()).toEqual({ themeApplied: false, languageApplied: false });
    expect(tauriMocks.handlers.get("settings-updated")).toHaveLength(1);

    tauriMocks.emit("settings-updated", { theme: "light", language: "en" });
    expect(document.documentElement.classList.contains("theme-light")).toBe(true);
    expect(document.documentElement.classList.contains("theme-dark")).toBe(false);
    expect(document.documentElement.lang).toBe("en");
    expect(windowLiveSettings()).toEqual({ themeApplied: true, languageApplied: true });

    prepareWindow("interject", new URLSearchParams("view=interject&targetHost=mac-a"));
    expect(document.documentElement.classList.contains("theme-dark")).toBe(false);
    expect(document.documentElement.classList.contains("theme-light")).toBe(false);
    expect(windowLiveSettings()).toEqual({ themeApplied: false, languageApplied: false });
  });
});
