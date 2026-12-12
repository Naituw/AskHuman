<script setup lang="ts">
// The settings window: a sidebar of pages on the left, the page chosen on the right. This file only
// assembles them: the shared state and each domain's logic are in ./settings/* (createSettingsContext
// provides them, the pages inject what they need), and where the window is lives in one route
// (settings/nav.ts) that the sidebar, search, deep links and in-page links all assign to. The bar over
// the page (SettingsBar) and the one floating tip belong to the window rather than to any page.
import { computed, onBeforeUnmount, onMounted, ref, watch, type Component } from "vue";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { applyLanguage } from "../i18n";
import { getSettings } from "../lib/ipc";
import { isMac } from "../lib/platform";
import { applyTheme } from "../lib/theme";
import type { ThemeMode, UiLanguage } from "../lib/types";
import { createSettingsContext } from "./settings/context";
import { routeAddress } from "./settings/nav";
import { mountLoads } from "./settings/pageData";
import AboutPage from "./settings/pages/AboutPage.vue";
import AgentPage from "./settings/pages/AgentPage.vue";
import AgentsHubPage from "./settings/pages/AgentsHubPage.vue";
import AwayPage from "./settings/pages/AwayPage.vue";
import GeneralPage from "./settings/pages/GeneralPage.vue";
import PreferenceSyncPage from "./settings/pages/PreferenceSyncPage.vue";
import ImChannelPage from "./settings/pages/ImChannelPage.vue";
import IosPage from "./settings/pages/IosPage.vue";
import LabsPage from "./settings/pages/LabsPage.vue";
import OverviewPage from "./settings/pages/OverviewPage.vue";
import PopupPage from "./settings/pages/PopupPage.vue";
import RemoteHubPage from "./settings/pages/RemoteHubPage.vue";
import TasksPage from "./settings/pages/TasksPage.vue";
import SettingsBar from "./settings/SettingsBar.vue";
import SettingsOverlays from "./settings/SettingsOverlays.vue";
import SettingsSearchResults from "./settings/SettingsSearchResults.vue";
import SettingsSidebar from "./settings/SettingsSidebar.vue";
import SetupBanner from "./settings/SetupBanner.vue";
import { useTip } from "./settings/shell/useTip";
import "./settings/settings.css";
import "./settings/shell/shell.css";
import "./settings/shell/pages.css";

const ctx = createSettingsContext();
const { config, route, limits, everydayIntegrationsReadOnly, secretsPresent, searchActive, searchQuery, savedTick } = ctx;

const showResults = computed(() => searchActive.value && searchQuery.value.trim() !== "");

const page = computed<Component>(() => {
  const { page, child } = route.value;
  switch (page) {
    case "overview":
      return OverviewPage;
    case "general":
      return child ? PreferenceSyncPage : GeneralPage;
    case "popup":
      return PopupPage;
    case "away":
      return AwayPage;
    case "agents":
      return child ? AgentPage : AgentsHubPage;
    case "remote":
      if (!child) return RemoteHubPage;
      if (child === "ios") return IosPage;
      if (child === "tasks") return TasksPage;
      return ImChannelPage;
    case "labs":
      return LabsPage;
    case "about":
      return AboutPage;
  }
});

// The "i" of a row explains itself in one bubble drawn over the page.
const mainEl = ref<HTMLElement | null>(null);
const tipEl = ref<HTMLElement | null>(null);
const { tip, hide: hideTip, onOver: tipOver, onOut: tipOut } = useTip(mainEl, tipEl);

// A page opens at its top, whatever the one before it was scrolled to. A jump to an element scrolls
// again once the page is there.
const scrollEl = ref<HTMLElement | null>(null);
// Once the page's own head has moved under the bar, the bar takes over saying where we are.
const scrolled = ref(false);
function onScroll() {
  scrolled.value = (scrollEl.value?.scrollTop ?? 0) > 6;
}
watch(
  () => routeAddress(route.value),
  () => {
    scrollEl.value?.scrollTo({ top: 0 });
    scrolled.value = false;
    hideTip();
  },
);
// macOS windows have no title bar to drag by (the traffic lights float over the window), so the
// strip at the top of the sidebar and the bar over the page drag it; elsewhere the system's title bar does.
const dragRegion = isMac ? "" : null;

// Nothing in this window has a save button: each change is saved as it is made, and the bar says so
// for a moment.
const savedShown = ref(false);
let savedTimer: number | undefined;
watch(savedTick, () => {
  savedShown.value = true;
  window.clearTimeout(savedTimer);
  savedTimer = window.setTimeout(() => {
    savedShown.value = false;
  }, 1500);
});

// Another window changed the language or the theme: this one follows.
let unlistenSettings: UnlistenFn | null = null;
let unlistenPreferences: UnlistenFn | null = null;
// A request to go somewhere while the window is open (`settings-goto-tab`, e.g. the tray's "channel
// problem" row). A new window takes it from its URL instead (`?tab=`).
let unlistenGoto: UnlistenFn | null = null;
onBeforeUnmount(() => {
  unlistenSettings?.();
  unlistenPreferences?.();
  unlistenGoto?.();
  window.clearTimeout(savedTimer);
});

onMounted(async () => {
  const payload = await getSettings();
  // Before `config`, so the first render already knows whether the Agents page exists.
  everydayIntegrationsReadOnly.value = payload.everydayIntegrationsReadOnly === true;
  config.value = payload.config;
  secretsPresent.value = payload.secretsPresent;
  applyTheme(payload.config.general.theme);
  applyLanguage(payload.config.general.language);
  unlistenPreferences = await listen<Record<string, unknown>>("preferences-updated", e => {
    ctx.acceptPreferences(e.payload);
  });
  unlistenSettings = await listen<{ theme?: ThemeMode; language?: UiLanguage }>("settings-updated", (e) => {
    if (e.payload.language) {
      applyLanguage(e.payload.language);
      ctx.acceptPreferences({ "general.language": e.payload.language });
    }
    if (typeof e.payload.theme === "string") {
      applyTheme(e.payload.theme);
      ctx.acceptPreferences({ "general.theme": e.payload.theme });
    }
  });
  unlistenGoto = await listen<string>("settings-goto-tab", (e) => {
    void ctx.goTo(e.payload);
  });
  // The page being opened, plus the window's own status (the sidebar's update count and the overview
  // are built from it) which starts in the background whatever page opens.
  const opening = ctx.runLoads(mountLoads(route.value, limits.value));
  // An address with an element (and an action) in the URL: wait for the page's data, then go.
  const raw = new URLSearchParams(window.location.search).get("tab") ?? "";
  if (raw.includes("#")) {
    await opening;
    await ctx.goTo(raw);
  }
});
</script>

<template>
  <div v-if="config" class="sx">
    <SettingsSidebar />
    <main
      ref="mainEl"
      class="sx-main"
      @mouseover="tipOver"
      @mouseout="tipOut"
      @focusin="tipOver"
      @focusout="tipOut"
      @scroll.capture="hideTip"
    >
      <SettingsBar :scrolled="scrolled" :saved="savedShown" :searching="showResults" :drag-region="dragRegion" />
      <div ref="scrollEl" class="sx-scroll" @scroll.passive="onScroll">
        <div class="sx-page">
          <SetupBanner />
          <SettingsSearchResults v-if="showResults" />
          <component :is="page" v-else :key="routeAddress(route)" />
        </div>
      </div>
      <div ref="tipEl" class="sx-tip" :class="{ on: tip.on }" :style="{ left: `${tip.left}px`, top: `${tip.top}px` }" role="tooltip" aria-hidden="true">
        {{ tip.text }}
      </div>
    </main>
    <SettingsOverlays />
  </div>
</template>
