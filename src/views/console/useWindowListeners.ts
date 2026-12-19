import { onBeforeUnmount } from "vue";
import { listen, type EventCallback, type UnlistenFn } from "@tauri-apps/api/event";
import { applyLanguage } from "../../i18n";
import { applyTheme } from "../../lib/theme";
import type { ThemeMode } from "../../lib/types";

/** Each registration owns its cleanup, even if a sibling rejects or the window closes first. */
export function useWindowListeners() {
  const listeners: UnlistenFn[] = [];
  let disposed = false;
  onBeforeUnmount(() => {
    disposed = true;
    for (const off of listeners) off();
  });
  async function subscribe<T>(name: string, handler: EventCallback<T>): Promise<void> {
    const off = await listen<T>(name, handler);
    if (disposed) off();
    else listeners.push(off);
  }

  // A late initial read must not overwrite newer live settings.
  function followAppearance(init: Promise<{ theme: ThemeMode; lang: string }>) {
    let themeChanged = false;
    let languageChanged = false;
    void init.then(value => {
      if (disposed) return;
      if (!themeChanged) applyTheme(value.theme);
      if (!languageChanged) applyLanguage(value.lang);
    }).catch(() => {});
    return subscribe<{ theme?: ThemeMode; language?: string }>("settings-updated", ({ payload }) => {
      if (typeof payload.theme === "string") {
        themeChanged = true;
        applyTheme(payload.theme);
      }
      if (typeof payload.language === "string") {
        languageChanged = true;
        applyLanguage(payload.language);
      }
    });
  }

  return { subscribe, followAppearance };
}
