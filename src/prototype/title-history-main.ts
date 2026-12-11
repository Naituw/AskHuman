import { createApp } from "vue";
import { emit } from "@tauri-apps/api/event";
import "../styles/tokens.css";
import "../styles/base.css";
import "../styles/controls.css";
import { i18n, ensureLocaleReady } from "../i18n";
import { applyTheme } from "../lib/theme";
import { installMock, periodTarget, readParams } from "./titleHistoryMock";

// The mock backend must be in place before the History window asks for its init payload.
const params = readParams();
installMock(params);
document.documentElement.classList.add("macos");
applyTheme(params.theme);

void ensureLocaleReady("history", params.lang).then(async () => {
  const { default: HistoryView } = await import("../views/HistoryView.vue");
  createApp(HistoryView).use(i18n).mount("#app");
  // `?period=1` re-targets the window the way the popup's "view this period" button does, once it has loaded.
  if (params.period) window.setTimeout(() => void emit("history-open-target", periodTarget()), 600);
});
