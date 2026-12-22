import { createI18n } from "vue-i18n";
import enPopup from "./en.popup";
import { resolveLocale, type Locale } from "./locale";
import type { UiLanguage } from "../lib/types";

export type LocaleScope = "popup" | "full";
// eslint-disable-next-line @typescript-eslint/no-explicit-any
export type MessageCatalog = Record<string, any>;

export interface LocaleLoaders {
  loadPopup(locale: Locale): Promise<MessageCatalog>;
  loadSecondary(locale: Locale): Promise<MessageCatalog>;
}

const defaultLoaders: LocaleLoaders = {
  async loadPopup(locale) {
    if (locale === "en") return enPopup;
    return (await import("./zh.popup")).default;
  },
  async loadSecondary(locale) {
    if (locale === "en") return (await import("./en.secondary")).default;
    return (await import("./zh.secondary")).default;
  },
};

export function isPopupRoute(view: string | null | undefined): boolean {
  return !view || view === "popup" || view === "popup-inbox" || view === "popup-mini" || view === "popup-flight" || view === "popup-peek";
}

export function createLocaleController(
  loaders: LocaleLoaders = defaultLoaders,
  initialEnPopup: MessageCatalog = enPopup,
) {
  const instance = createI18n({
    legacy: false,
    locale: "en",
    fallbackLocale: "en",
    messages: { en: { ...initialEnPopup } as typeof enPopup, zh: {} as typeof enPopup },
  });

  const loadedPopup = new Set<Locale>(["en"]);
  const loadedSecondary = new Set<Locale>();
  const inflight = new Map<string, Promise<void>>();
  let activeScope: LocaleScope = "popup";
  let languageSeq = 0;
  let pendingSwitch: Promise<void> | null = null;

  function syncDocumentLang(loc: Locale): void {
    if (typeof document !== "undefined" && document.documentElement) {
      document.documentElement.lang = loc === "zh" ? "zh-CN" : "en";
    }
  }

  function setActiveLocale(loc: Locale): void {
    instance.global.locale.value = loc;
    syncDocumentLang(loc);
  }

  function loadChunk(locale: Locale, kind: "popup" | "secondary"): Promise<void> {
    const doneSet = kind === "popup" ? loadedPopup : loadedSecondary;
    if (doneSet.has(locale)) return Promise.resolve();
    const key = `${locale}:${kind}`;
    const existing = inflight.get(key);
    if (existing) return existing;
    const loader = kind === "popup" ? loaders.loadPopup : loaders.loadSecondary;
    const promise = loader(locale)
      .then((messages) => {
        instance.global.mergeLocaleMessage(locale, messages);
        doneSet.add(locale);
      })
      .finally(() => {
        inflight.delete(key);
      });
    inflight.set(key, promise);
    return promise;
  }

  function isLoaded(locale: Locale, scope: LocaleScope): boolean {
    if (!loadedPopup.has(locale)) return false;
    if (scope === "full") {
      return loadedSecondary.has(locale) && loadedSecondary.has("en");
    }
    return true;
  }

  async function ensureScope(locale: Locale, scope: LocaleScope): Promise<void> {
    const tasks: Promise<void>[] = [loadChunk(locale, "popup")];
    if (scope === "full") {
      tasks.push(loadChunk("en", "secondary"));
      if (locale !== "en") {
        tasks.push(loadChunk(locale, "secondary"));
      }
    }
    await Promise.all(tasks);
  }

  async function ensureLocaleReady(
    view: string | null | undefined,
    lang: UiLanguage | string | undefined,
  ): Promise<Locale> {
    activeScope = isPopupRoute(view) ? "popup" : "full";
    const loc = resolveLocale(lang);
    const seq = ++languageSeq;
    try {
      await ensureScope(loc, activeScope);
    } catch (err) {
      console.warn(`failed to load locale chunk (${loc}/${activeScope})`, err);
    }
    if (seq === languageSeq) {
      setActiveLocale(loadedPopup.has(loc) ? loc : "en");
    }
    return loc;
  }

  function applyLanguage(lang: UiLanguage | string | undefined): Locale {
    const loc = resolveLocale(lang);
    const seq = ++languageSeq;
    if (isLoaded(loc, activeScope)) {
      pendingSwitch = null;
      setActiveLocale(loc);
      return loc;
    }
    const task = ensureScope(loc, activeScope)
      .then(() => {
        if (seq === languageSeq) {
          setActiveLocale(loc);
        }
      })
      .catch((err) => {
        console.warn(`failed to load locale chunk (${loc}/${activeScope})`, err);
      })
      .finally(() => {
        if (pendingSwitch === task) pendingSwitch = null;
      });
    pendingSwitch = task;
    return loc;
  }

  /**
   * A window of the popup scope that has to show something from the full catalog (a todo's thread, opened beside a
   * message) widens its scope. A later language switch then loads the full catalog too.
   */
  async function widenToFull(lang: UiLanguage | string | undefined): Promise<void> {
    activeScope = "full";
    await ensureScope(resolveLocale(lang), "full");
  }

  function preloadLocale(view: string | null | undefined, lang: UiLanguage | string | undefined): void {
    const scope: LocaleScope = isPopupRoute(view) ? "popup" : "full";
    const loc = resolveLocale(lang);
    if (isLoaded(loc, scope)) return;
    void ensureScope(loc, scope).catch(() => {});
  }

  function pendingLocalePromise(): Promise<void> | null {
    return pendingSwitch;
  }

  async function loadAllLocales(): Promise<void> {
    activeScope = "full";
    await Promise.all([
      loadChunk("en", "popup"),
      loadChunk("en", "secondary"),
      loadChunk("zh", "popup"),
      loadChunk("zh", "secondary"),
    ]);
  }

  function isLocaleReady(
    view: string | null | undefined,
    lang: UiLanguage | string | undefined,
  ): boolean {
    const scope: LocaleScope = isPopupRoute(view) ? "popup" : "full";
    return isLoaded(resolveLocale(lang), scope);
  }

  return {
    i18n: instance,
    applyLanguage,
    ensureLocaleReady,
    widenToFull,
    isLocaleReady,
    preloadLocale,
    pendingLocalePromise,
    loadAllLocales,
    isLoaded,
  };
}

const controller = createLocaleController();

export const i18n = controller.i18n;
export const applyLanguage = controller.applyLanguage;
export const ensureLocaleReady = controller.ensureLocaleReady;
export const widenLocaleToFull = controller.widenToFull;
export const isLocaleReady = controller.isLocaleReady;
export const preloadLocale = controller.preloadLocale;
export const pendingLocalePromise = controller.pendingLocalePromise;
export const loadAllLocalesForTests = controller.loadAllLocales;
export { resolveLocale };
export type { Locale };
