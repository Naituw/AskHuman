import { createApp } from "vue";
import "../styles/tokens.css";
import "../styles/base.css";
import "../styles/controls.css";
import { i18n, applyLanguage } from "../i18n";
import { applyTheme } from "../lib/theme";
import { noteGroupsStage } from "../views/popup/noteGroups";
import { installLiveMock, readLiveParams } from "./noteGroupLiveMock";

// The mock backend must be in place before the inbox asks for its snapshot, and the stage switch must be on before any
// request gets its scope.
const params = readLiveParams();
installLiveMock(params);
noteGroupsStage.enabled = true;
document.documentElement.classList.add("macos");
applyTheme(params.theme);
applyLanguage("zh");

void import("../views/PopupInboxView.vue").then(({ default: View }) => {
  createApp(View).use(i18n).mount("#app");
});
