import { createApp } from "vue";
import { listen } from "@tauri-apps/api/event";
import App from "./App.vue";
import "./styles/tokens.css";
import "./styles/base.css";
import "./styles/controls.css";
import { i18n, applyLanguage, ensureLocaleReady, isPopupRoute, resolveLocale } from "./i18n";
import { mark as perfMarkFe } from "./lib/perf";
import { isMacOverlayView, mountMacTitlebarDrag } from "./lib/macTitlebarDrag";
import { applyTheme, applyWindowMaterial } from "./lib/theme";
import type { ThemeMode, WindowEffect } from "./lib/types";

function isWindowEffect(value: string | null): value is WindowEffect {
  return value === "glass" || value === "blur" || value === "solid";
}

async function bootstrap() {
  perfMarkFe("fe.bootstrap");
  const params = new URLSearchParams(location.search);
  const initialEffect = params.get("effect");
  if (
    document.documentElement.classList.contains("macos") &&
    isWindowEffect(initialEffect)
  ) {
    applyWindowMaterial(initialEffect);
  }
  void listen<WindowEffect>("window-effect-changed", (event) => {
    applyWindowMaterial(event.payload);
  });
  const view = params.get("view") ?? "popup";
  const initialLang = params.get("lang") ?? "auto";
  // The empty inbox and the notification do not have an active question to apply preferences.
  if (view === "popup-inbox" || view === "popup-mini") {
    const theme = params.get("theme");
    applyTheme(theme === "light" || theme === "dark" ? theme : "system");
    void listen<{ theme?: ThemeMode; language?: string }>("settings-updated", ({ payload }) => {
      if (payload.theme) applyTheme(payload.theme);
      if (payload.language) applyLanguage(payload.language);
    });
  }
  // Mount English popups synchronously with zero await; load non-English popup or secondary
  // route catalogs before mounting so templates never flash raw i18n keys.
  if (isPopupRoute(view) && resolveLocale(initialLang) === "en") {
    applyLanguage("en");
  } else {
    await ensureLocaleReady(view, initialLang);
  }
  createApp(App).use(i18n).mount("#app");
  if (document.documentElement.classList.contains("macos") && isMacOverlayView(view)) {
    mountMacTitlebarDrag();
  }
  perfMarkFe("fe.mounted");
}

void bootstrap();
