<script setup lang="ts">
// The settings window: a sidebar of pages on the left, the page chosen on the right. This file only
// assembles them: the shared state and each domain's logic are in ./settings/* (createSettingsContext
// provides them, the pages inject what they need), and where the window is lives in one route
// (settings/nav.ts) that the sidebar, search, deep links and in-page links all assign to. The bar over
// the page (SettingsBar) and the one floating tip belong to the window rather than to any page.
import { computed, onBeforeUnmount, onMounted, ref, shallowRef, watch, type Component } from "vue";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { applyLanguage, widenLocaleToFull } from "../i18n";
import { getSettingsFast, getSettingsSecretPresence } from "../lib/ipc";
import { isMac } from "../lib/platform";
import { applyTheme } from "../lib/theme";
import type { AgentId, DaemonLifecycleMode, ThemeMode, UiLanguage } from "../lib/types";
import { createSettingsContext } from "./settings/context";
import { resolveSettingsTarget, routeAddress, type SettingsRoute } from "./settings/nav";
import { mountLoads } from "./settings/pageData";
import SettingsBar from "./settings/SettingsBar.vue";
import SettingsOverlays from "./settings/SettingsOverlays.vue";
import SettingsSearchResults from "./settings/SettingsSearchResults.vue";
import SettingsSidebar from "./settings/SettingsSidebar.vue";
import SetupBanner from "./settings/SetupBanner.vue";
import { useTip } from "./settings/shell/useTip";
import "./settings/settings.css";
import "./settings/shell/shell.css";
import "./settings/shell/pages.css";

const props = defineProps<{ embedded?: { address: string } }>();
const detail = defineModel<boolean>("detail");
const emit = defineEmits<{ restart: []; loadFailed: [error: string] }>();
const initial = props.embedded;
const ctx = createSettingsContext(initial && {
  address: initial.address,
  onNavigate: () => { detail.value = true; },
  restart: () => emit("restart"),
});
const { config, route: requestedRoute, limits, everydayIntegrationsReadOnly, secretsPresent, secretsReady, searchActive, searchQuery, savedTick } = ctx;

const showResults = computed(() => searchActive.value && searchQuery.value.trim() !== "");

let ready = false;
let disposed = false;
function followTarget(address: string) {
  void ctx.goTo(address);
}
watch(() => props.embedded, target => {
  if (ready && target?.address) followTarget(target.address);
});
watch(searchActive, active => {
  if (initial && active) detail.value = false;
});

function lazyPage(load: () => Promise<{ default: Component }>) {
  // Use the resolved component directly, so the first render cannot be an async placeholder.
  // The module loader shares successful imports without retaining a rejected promise here.
  return async () => (await load()).default;
}

const pages = {
  AboutPage: lazyPage(() => import("./settings/pages/AboutPage.vue")),
  AgentBehaviorPage: lazyPage(() => import("./settings/pages/AgentBehaviorPage.vue")),
  AgentPage: lazyPage(() => import("./settings/pages/AgentPage.vue")),
  AgentsHubPage: lazyPage(() => import("./settings/pages/AgentsHubPage.vue")),
  AwayPage: lazyPage(() => import("./settings/pages/AwayPage.vue")),
  GeneralPage: lazyPage(() => import("./settings/pages/GeneralPage.vue")),
  PreferenceSyncPage: lazyPage(() => import("./settings/pages/PreferenceSyncPage.vue")),
  TodoSyncPage: lazyPage(() => import("./settings/pages/TodoSyncPage.vue")),
  ImChannelPage: lazyPage(() => import("./settings/pages/ImChannelPage.vue")),
  IosPage: lazyPage(() => import("./settings/pages/IosPage.vue")),
  OverviewPage: lazyPage(() => import("./settings/pages/OverviewPage.vue")),
  PopupPage: lazyPage(() => import("./settings/pages/PopupPage.vue")),
  RemoteHubPage: lazyPage(() => import("./settings/pages/RemoteHubPage.vue")),
  TasksPage: lazyPage(() => import("./settings/pages/TasksPage.vue")),
};

function pageFor({ page, child }: SettingsRoute) {
  switch (page) {
    case "overview":
      return pages.OverviewPage;
    case "general":
      if (child === "preference-sync") return pages.PreferenceSyncPage;
      if (child === "todo-sync") return pages.TodoSyncPage;
      return pages.GeneralPage;
    case "popup":
      return pages.PopupPage;
    case "away":
      return pages.AwayPage;
    case "agents":
      if (!child) return pages.AgentsHubPage;
      if (child === "behavior") return pages.AgentBehaviorPage;
      return pages.AgentPage;
    case "remote":
      if (!child) return pages.RemoteHubPage;
      if (child === "ios") return pages.IosPage;
      if (child === "tasks") return pages.TasksPage;
      return pages.ImChannelPage;
    case "about":
      return pages.AboutPage;
  }
}

// Domain loads follow the requested route immediately. The sidebar, bar and mounted page
// keep their old route together until the new chunk (including its CSS) is ready. In
// particular an Agent or channel page must never read another page's child id.
const route = shallowRef(requestedRoute.value);
ctx.route = computed({ get: () => route.value, set: next => { requestedRoute.value = next; } });
const page = shallowRef<Component>();
const pageFailed = ref(false);
let mountedAddress = "";
async function onPageMounted() {
  const { page, child } = route.value;
  const address = routeAddress(route.value);
  // Tasks links can jump directly to a lifecycle row as soon as the page signals its mount.
  if (page === "agents" && child && child !== "behavior") await ctx.ensureIntegration(child as AgentId);
  if (disposed || address !== routeAddress(route.value)) return;
  mountedAddress = address;
  ctx.pageMounted(address);
}
watch(showResults, searching => {
  if (searching) mountedAddress = "";
});

// Start the initial chunk alongside getSettingsFast. Limits learned from the config can
// supersede that first request before the window has ever shown a page.
const openingNavigation = ctx.navigation.value;
const initialTarget = resolveSettingsTarget(initial?.address ?? new URLSearchParams(window.location.search).get("tab") ?? "");
function retryPage() {
  if (ctx.navigation.value === openingNavigation && initialTarget) return ctx.openTarget(initialTarget, ctx.closeSearch);
  return ctx.retryNavigation();
}

watch([ctx.navigation, () => routeAddress(requestedRoute.value)], async ([generation, address], _, onCleanup) => {
  let current = true;
  onCleanup(() => { current = false; });
  const next = requestedRoute.value;
  ctx.beginPageMount();
  pageFailed.value = false;
  if (!config.value) page.value = undefined;
  let component: Component;
  try {
    component = await pageFor(next)();
  } catch (error) {
    if (!current) return;
    ctx.pageLoadFailed();
    pageFailed.value = true;
    if (initial && !page.value) emit("loadFailed", String(error));
    return;
  }
  if (!current || generation !== ctx.navigation.value) return;
  page.value = component;
  route.value = next;
  ctx.pageLoaded();
  if (address === mountedAddress) ctx.pageMounted(address);
}, { immediate: true, flush: "sync" });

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
defineExpose({
  savedShown,
  saveError: ctx.saveError,
  flushSettings: ctx.flushSettings,
  retry: ctx.persist,
  closeSearch: ctx.closeSearch,
  searchActive: ctx.searchActive,
});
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
  disposed = true;
  unlistenSettings?.();
  unlistenPreferences?.();
  unlistenGoto?.();
  window.clearTimeout(savedTimer);
});

const presenceFailed = ref(false);
async function loadSecretPresence() {
  presenceFailed.value = false;
  try {
    const presence = await getSettingsSecretPresence();
    if (disposed) return;
    secretsPresent.value = presence;
    secretsReady.value = true;
  } catch {
    presenceFailed.value = true;
  }
}

onMounted(async () => {
  void loadSecretPresence();
  const payload = await getSettingsFast().catch(error => {
    if (!initial) throw error;
    if (!disposed) emit("loadFailed", String(error));
    return null;
  });
  if (!payload) return;
  if (initial) await widenLocaleToFull(payload.config.general.language);
  if (disposed) return;
  // Before `config`, so the first render already knows whether the Agents page exists.
  everydayIntegrationsReadOnly.value = payload.everydayIntegrationsReadOnly === true;
  config.value = payload.config;
  applyTheme(payload.config.general.theme);
  applyLanguage(payload.config.general.language);
  unlistenPreferences = await listen<Record<string, unknown>>("preferences-updated", e => {
    ctx.acceptPreferences(e.payload);
  });
  if (disposed) { unlistenPreferences(); return; }
  unlistenSettings = await listen<{
    theme?: ThemeMode;
    language?: UiLanguage;
    newWindowDesign?: boolean;
    daemonLifecycle?: DaemonLifecycleMode;
  }>("settings-updated", (e) => {
    const { newWindowDesign, language, theme, daemonLifecycle } = e.payload;
    if (typeof newWindowDesign === "boolean") ctx.acceptWindowDesign(newWindowDesign);
    if (language) ctx.acceptPreferences({ "general.language": language });
    if (theme) ctx.acceptPreferences({ "general.theme": theme });
    if (daemonLifecycle) ctx.acceptPreferences({ "general.daemonLifecycle": daemonLifecycle });
    if (!initial && config.value) {
      if (language) applyLanguage(config.value.general.language);
      if (theme) applyTheme(config.value.general.theme);
    }
  });
  if (disposed) { unlistenSettings(); return; }
  if (!initial) {
    unlistenGoto = await listen<string>("settings-goto-tab", (e) => followTarget(e.payload));
  }
  // The page being opened, plus the window's own status (the sidebar's update count and the overview
  // are built from it) which starts in the background whatever page opens.
  const opening = ctx.runLoads(mountLoads(requestedRoute.value, limits.value));
  ready = true;
  if (props.embedded && props.embedded !== initial) followTarget(props.embedded.address);
  else if (initialTarget?.element) {
    // A newer target can supersede the opening jump while its own Agent is still loading.
    await opening;
    if (disposed || openingNavigation !== ctx.navigation.value) return;
    ctx.jumpElement.value = initialTarget.element;
    await ctx.gotoSettingsTarget(initialTarget.element, undefined, initialTarget.action, openingNavigation);
  }
});
</script>

<template>
  <div v-if="pageFailed" role="alert">
    {{ $t("popup.settingsPanel.loadError") }}
    <button type="button" @click="retryPage">{{ $t("popup.settingsPanel.retry") }}</button>
  </div>
  <div v-if="config && page" class="sx" :class="{ 'sx-embedded': embedded, 'sx-detail': embedded && detail, 'sx-searching': embedded && showResults }">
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
      <SettingsBar :scrolled="scrolled" :saved="!embedded && savedShown" :searching="showResults" :drag-region="dragRegion" />
      <div ref="scrollEl" class="sx-scroll" @scroll.passive="onScroll">
        <div class="sx-page">
          <SetupBanner />
          <div v-if="presenceFailed" role="alert" data-testid="secret-presence-error">
            {{ $t("popup.settingsPanel.loadError") }}
            <button class="btn" type="button" @click="loadSecretPresence">{{ $t("popup.settingsPanel.retry") }}</button>
          </div>
          <div v-if="!embedded && ctx.saveError.value" role="alert" data-testid="settings-save-error">
            {{ ctx.saveError.value }}
            <button class="btn" type="button" @click="ctx.persist()">{{ $t("popup.settingsPanel.retry") }}</button>
          </div>
          <SettingsSearchResults v-if="showResults" />
          <component :is="page" v-else :key="routeAddress(route)" @vue:mounted="onPageMounted" />
        </div>
      </div>
      <div ref="tipEl" class="sx-tip" :class="{ on: tip.on }" :style="{ left: `${tip.left}px`, top: `${tip.top}px` }" role="tooltip" aria-hidden="true">
        {{ tip.text }}
      </div>
    </main>
    <SettingsOverlays />
  </div>
</template>
