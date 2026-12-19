import { createApp } from "vue";
import App from "./App.vue";
import "./styles/tokens.css";
import "./styles/base.css";
import "./styles/controls.css";
import { i18n, applyLanguage, ensureLocaleReady, isPopupRoute, resolveLocale } from "./i18n";
import { mark as perfMarkFe } from "./lib/perf";
import { isMacOverlayView, mountMacTitlebarDrag } from "./lib/macTitlebarDrag";
import { prepareWindow } from "./SecondaryApp.vue";

async function bootstrap() {
  perfMarkFe("fe.bootstrap");
  const params = new URLSearchParams(location.search);
  const view = params.get("view") ?? "popup";
  const initialLang = params.get("lang") ?? "auto";
  prepareWindow(view, params);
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
