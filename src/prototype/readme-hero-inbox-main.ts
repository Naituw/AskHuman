import "./sandboxStorage";
import { createApp } from "vue";
import "../styles/tokens.css";
import "../styles/base.css";
import "../styles/controls.css";
import { i18n, applyLanguage } from "../i18n";
import { applyTheme } from "../lib/theme";
import { addAnnotation } from "./annotationDrive";
import { installMock, notesFor, readParams } from "./readmeHeroMock";
import "./readme-hero.css";

// The content of the README hero window: the product's persistent inbox window on a mocked backend. It is a page of its
// own (shown in an iframe by readme-hero.html) so that it has the window's viewport, as it has in the app.
// The mock backend must be in place before the window asks for its snapshot.
try { localStorage.removeItem("askhuman.inbox.sidebar"); } catch { /* opaque origin */ }
const params = readParams();
const scene = new URLSearchParams(location.search).get("scene") ?? "notes";
installMock(params);
const root = document.documentElement;
root.lang = params.lang === "zh" ? "zh-CN" : "en";
root.classList.add("macos", "rh-page");
applyTheme(params.theme);
applyLanguage(params.lang);

void import("../views/PopupInboxView.vue").then(async ({ default: View }) => {
  createApp(View).use(i18n).mount("#app");
  // `?scene=notes` (the default) writes two notes on the message the way a person does; `?scene=idle` leaves it as it opens.
  if (scene !== "notes") return;
  for (const note of notesFor(params.lang)) await addAnnotation(note.phrase, note.text);
});
