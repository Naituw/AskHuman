import { createApp } from "vue";
import "../styles/tokens.css";
import "../styles/base.css";
import "../styles/controls.css";
import { i18n, applyLanguage } from "../i18n";
import { applyTheme } from "../lib/theme";
import { installLiveMock, readLiveParams } from "./requestPageLiveMock";

// The mock backend must be in place before the inbox asks for its snapshot.
const params = readLiveParams();
const query = new URLSearchParams(location.search);
const verification = query.has("verify") ? await import("./requestPageLiveVerification") : null;
if (query.has("batchExperiment")) (await import("./requestPageBatchExperiment")).installBatchExperiment(params, query);
else if (query.has("inputExperiment")) (await import("./requestPageInputExperiment")).installInputExperiment(params, query);
else if (query.has("cancelCheck")) (await import("./requestPageCancelVerification")).installCancelVerificationMock(params, query);
else if (query.has("dropCheck")) (await import("./requestPageDropVerification")).installDropVerificationMock(params, query);
else if (query.has("footerCheck")) (await import("./requestPageFooterVerification")).installFooterVerificationMock(params, query);
else if (query.has("appearance")) (await import("./requestPageAppearanceVerification")).installAppearanceVerificationMock(params, query);
else if (verification) verification.installVerificationMock(params, query);
else installLiveMock(params);
document.documentElement.classList.add("macos");
applyTheme(params.theme);
applyLanguage("zh");

void import("../views/PopupInboxView.vue").then(({ default: View }) => {
  const app = createApp(View).use(i18n);
  verification?.observeMembers(app);
  app.mount("#app");
});
