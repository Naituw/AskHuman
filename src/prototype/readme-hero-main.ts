import { createApp } from "vue";
import "../styles/tokens.css";
import "../styles/base.css";
import { applyTheme } from "../lib/theme";
import { readParams } from "./readmeHeroMock";

// The wrapper page: a soft desk with a fake macOS window on it. The window's content is readme-hero-inbox.html.
const params = readParams();
document.documentElement.classList.add("an-frame");
applyTheme(params.theme);

void import("./ReadmeHeroFrame.vue").then(({ default: Frame }) => {
  createApp(Frame).mount("#app");
});
