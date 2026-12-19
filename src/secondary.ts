import { createApp } from "vue";
import SecondaryApp, { prepareWindow, secondaryViewLoader } from "./SecondaryApp.vue";
import "./styles/tokens.css";
import "./styles/base.css";
import "./styles/controls.css";
import { ensureLocaleReady, i18n } from "./i18n";
import { isMacOverlayView, mountMacTitlebarDrag } from "./lib/macTitlebarDrag";
import { mark as perfMarkFe } from "./lib/perf";

async function bootstrap() {
  perfMarkFe("fe.bootstrap");
  const params = new URLSearchParams(location.search);
  const view = params.get("view") ?? "settings";
  const loadViewComponent = secondaryViewLoader(view);
  if (!loadViewComponent) throw new Error(`Unknown secondary view: ${view}`);
  prepareWindow(view, params);
  const [{ default: viewComponent }] = await Promise.all([
    loadViewComponent(),
    ensureLocaleReady(view, params.get("lang") ?? "auto"),
  ]);
  createApp(SecondaryApp, { viewComponent }).use(i18n).mount("#app");
  if (document.documentElement.classList.contains("macos") && isMacOverlayView(view)) {
    mountMacTitlebarDrag();
  }
  perfMarkFe("fe.mounted");
}

void bootstrap();
