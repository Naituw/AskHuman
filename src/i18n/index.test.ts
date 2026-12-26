// @vitest-environment node
import { describe, expect, it, vi } from "vitest";
import { createLocaleController, isPopupRoute, type LocaleLoaders } from "./index";

function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (reason?: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

describe("lazy locale loader", () => {
  it("loads popup messages eagerly for en and defers secondary and zh catalogs", async () => {
    const loadPopup = vi.fn(async (locale: "en" | "zh") =>
      locale === "zh" ? { popup: { send: "发送" } } : { popup: { send: "Send" } },
    );
    const loadSecondary = vi.fn(async (locale: "en" | "zh") =>
      locale === "zh" ? { settings: { title: "设置" } } : { settings: { title: "Settings" } },
    );
    const ctrl = createLocaleController(
      { loadPopup, loadSecondary },
      { popup: { send: "Send", onlyEn: "English only" } },
    );

    expect(ctrl.isLoaded("en", "popup")).toBe(true);
    expect(ctrl.isLoaded("zh", "popup")).toBe(false);
    expect(ctrl.isLoaded("en", "full")).toBe(false);
    expect(ctrl.i18n.global.t("popup.send")).toBe("Send");

    await ctrl.ensureLocaleReady("popup-inbox", "zh");
    expect(loadPopup).toHaveBeenCalledWith("zh");
    expect(loadSecondary).not.toHaveBeenCalled();
    expect(ctrl.i18n.global.locale.value).toBe("zh");
    expect(ctrl.i18n.global.t("popup.send")).toBe("发送");
    // Missing keys fall back to the eagerly bundled English popup catalog.
    expect(ctrl.i18n.global.t("popup.onlyEn")).toBe("English only");

    await ctrl.ensureLocaleReady("settings", "zh");
    expect(loadSecondary).toHaveBeenCalledWith("en");
    expect(loadSecondary).toHaveBeenCalledWith("zh");
    expect(ctrl.i18n.global.t("settings.title")).toBe("设置");
  });

  it("loads the full catalog on demand for a popup and keeps it for later language switches", async () => {
    const loadPopup = vi.fn(async (locale: "en" | "zh") =>
      locale === "zh" ? { popup: { send: "发送" } } : { popup: { send: "Send" } },
    );
    const loadSecondary = vi.fn(async (locale: "en" | "zh") =>
      locale === "zh"
        ? { todosWin: { thread: { title: "讨论" } } }
        : { todosWin: { thread: { title: "Thread" } } },
    );
    const ctrl = createLocaleController({ loadPopup, loadSecondary }, { popup: { send: "Send" } });

    await ctrl.ensureLocaleReady("popup", "en");
    expect(loadSecondary).not.toHaveBeenCalled();
    await ctrl.widenToFull("en");
    expect(ctrl.i18n.global.t("todosWin.thread.title")).toBe("Thread");

    // A language switch afterwards brings the full catalog of the new language along.
    ctrl.applyLanguage("zh");
    await ctrl.pendingLocalePromise();
    expect(loadSecondary).toHaveBeenCalledWith("zh");
    expect(ctrl.i18n.global.t("todosWin.thread.title")).toBe("讨论");
  });

  it("ignores stale out-of-order locale loads when switching rapidly", async () => {
    const zhGate = deferred<Record<string, unknown>>();
    const loaders: LocaleLoaders = {
      loadPopup: vi.fn((locale) =>
        locale === "zh" ? zhGate.promise : Promise.resolve({ popup: { send: "Send" } }),
      ),
      loadSecondary: vi.fn(async () => ({})),
    };
    const ctrl = createLocaleController(loaders, { popup: { send: "Send" } });

    ctrl.applyLanguage("zh");
    // Switch back to en before zh finishes loading.
    ctrl.applyLanguage("en");
    expect(ctrl.i18n.global.locale.value).toBe("en");

    zhGate.resolve({ popup: { send: "发送" } });
    await Promise.resolve();
    await Promise.resolve();
    expect(ctrl.i18n.global.locale.value).toBe("en");
  });

  it("keeps English active when a locale chunk fails to import", async () => {
    const warn = vi.spyOn(console, "warn").mockImplementation(() => {});
    const loaders: LocaleLoaders = {
      loadPopup: vi.fn(async () => {
        throw new Error("chunk failed");
      }),
      loadSecondary: vi.fn(async () => ({})),
    };
    const ctrl = createLocaleController(loaders, { popup: { send: "Send" } });

    await ctrl.ensureLocaleReady("popup", "zh");
    expect(ctrl.i18n.global.locale.value).toBe("en");
    expect(ctrl.i18n.global.t("popup.send")).toBe("Send");
    warn.mockRestore();
  });

  it("classifies popup routes accurately", () => {
    expect(isPopupRoute(null)).toBe(true);
    expect(isPopupRoute("popup")).toBe(true);
    expect(isPopupRoute("popup-inbox")).toBe(true);
    expect(isPopupRoute("settings")).toBe(false);
    expect(isPopupRoute("history")).toBe(false);
  });

  it("includes ComposerAttachments keys in both popup catalogs", async () => {
    const ctrl = createLocaleController();
    expect(ctrl.i18n.global.t("popup.removeAttachment")).toBe("Remove attachment");
    expect(ctrl.i18n.global.t("popup.attachmentUnavailable")).toBe("Source file is unavailable");
    await ctrl.ensureLocaleReady("popup", "zh");
    expect(ctrl.i18n.global.t("popup.removeAttachment")).toBe("移除附件");
    expect(ctrl.i18n.global.t("popup.attachmentUnavailable")).toBe("源文件已不可用");
  });

  it("syncs document.documentElement.lang with the active locale and ignores stale loads", async () => {
    const fakeDoc = { documentElement: { lang: "zh-CN" } };
    vi.stubGlobal("document", fakeDoc);
    const zhGate = deferred<Record<string, unknown>>();
    const loaders: LocaleLoaders = {
      loadPopup: vi.fn((locale) =>
        locale === "zh" ? zhGate.promise : Promise.resolve({ popup: { send: "Send" } }),
      ),
      loadSecondary: vi.fn(async () => ({})),
    };
    const ctrl = createLocaleController(loaders, { popup: { send: "Send" } });
    try {
      await ctrl.ensureLocaleReady("popup-inbox", "en");
      expect(fakeDoc.documentElement.lang).toBe("en");

      // Start an async switch to zh, then switch back to en before zh settles.
      ctrl.applyLanguage("zh");
      const pendingZh = ctrl.pendingLocalePromise();
      expect(pendingZh).not.toBeNull();
      expect(fakeDoc.documentElement.lang).toBe("en");
      ctrl.applyLanguage("en");
      expect(fakeDoc.documentElement.lang).toBe("en");

      zhGate.resolve({ popup: { send: "发送" } });
      await pendingZh;
      expect(ctrl.i18n.global.locale.value).toBe("en");
      expect(fakeDoc.documentElement.lang).toBe("en");

      // Switching to the now-loaded zh catalog updates documentElement.lang to zh-CN.
      ctrl.applyLanguage("zh");
      expect(fakeDoc.documentElement.lang).toBe("zh-CN");
      ctrl.applyLanguage("en");
      expect(fakeDoc.documentElement.lang).toBe("en");
    } finally {
      vi.unstubAllGlobals();
    }
  });
});
