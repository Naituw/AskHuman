import { createApp } from "vue";
import "../styles/tokens.css";
import "../styles/base.css";
import "../styles/controls.css";
import { i18n, applyLanguage } from "../i18n";
import { applyTheme } from "../lib/theme";
import { installLiveMock, readLiveParams } from "./noteGroupLiveMock";

// The mock backend must be in place before the inbox asks for its snapshot.
const params = readLiveParams();
installLiveMock(params);
document.documentElement.classList.add("macos");
applyTheme(params.theme);
applyLanguage("zh");

void import("../views/PopupInboxView.vue").then(({ default: View }) => {
  createApp(View).use(i18n).mount("#app");
});
