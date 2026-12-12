<script setup lang="ts">
// The settings window's sidebar: the search field, the pages grouped by what they are for, the
// sub-pages of Agents and Remote control folded under their page, and the app's version at the
// foot. What it says about a place besides its name (a count, a dot, a state) comes from
// navStatus.ts, the same verdicts the overview shows.
import { computed, ref } from "vue";
import { useI18n } from "vue-i18n";
import { isMac } from "../../lib/platform";
import BrandBadge from "../setup/BrandBadge.vue";
import { useSettingsContext } from "./context";
import {
  childrenOf,
  NAV_SECTIONS,
  routeEquals,
  type Page,
  type SettingsRoute,
} from "./nav";
import { PAGE_TILES, pageLabelKey, routeLabel } from "./navLabels";
import { buildNavStatus } from "./navStatus";
import SIcon from "./shell/SIcon.vue";

const { t } = useI18n();
const ctx = useSettingsContext();
const {
  route,
  limits,
  navigate,
  config,
  modes,
  modeReadError,
  piVersionLoading,
  integrationLoading,
  channelCardState,
  updateInfo,
  appVersion,
  searchActive,
  searchQuery,
  searchInputEl,
  openSearch,
  closeSearch,
  onSearchKeydown,
} = ctx;

const status = computed(() =>
  buildNavStatus({
    config: config.value,
    limits: limits.value,
    modes: modes.value,
    modeReadError: modeReadError.value,
    piVersionLoading: piVersionLoading.value,
    integrationLoading: integrationLoading.value,
    channelState: channelCardState,
    updateAvailable: updateInfo.value?.available === true,
  }),
);

// A page with sub-pages unfolds while the window is inside it; a click on its arrow overrides that
// either way, so the list stays as the person left it.
const expanded = ref<Partial<Record<Page, boolean>>>({});
function isOpen(page: Page): boolean {
  return expanded.value[page] ?? route.value.page === page;
}
function toggleFold(page: Page) {
  expanded.value = { ...expanded.value, [page]: !isOpen(page) };
}

function visiblePages(pages: readonly Page[]): Page[] {
  return pages.filter((page) => !(page === "agents" && limits.value.everydayIntegrationsReadOnly));
}

function selected(page: Page) {
  return route.value.page === page && (!route.value.child || !childrenOf(page, limits.value).length);
}
const sections = computed(() =>
  NAV_SECTIONS.map((section) => ({ ...section, pages: visiblePages(section.pages) })).filter(
    (section) => section.pages.length > 0,
  ),
);

function go(next: SettingsRoute) {
  closeSearch();
  navigate(next);
  // Choosing a page shows its sub-pages, even if they were folded away before.
  if (next.child === "" && childrenOf(next.page, limits.value).length > 0) {
    expanded.value = { ...expanded.value, [next.page]: true };
  }
}

function pageTitle(page: Page): string {
  return t(pageLabelKey(page));
}

const dragRegion = isMac ? "" : null;
const shortcut = isMac ? "⌘F" : "Ctrl+F";
</script>

<template>
  <aside class="sx-side">
    <div class="sx-side-top" :data-tauri-drag-region="dragRegion"></div>
    <nav class="sx-nav" :aria-label="t('settings.ui.nav.label')">
      <button
        v-if="!searchActive"
        type="button"
        class="sx-search"
        :title="t('settings.ui.search.open')"
        :aria-label="t('settings.ui.search.open')"
        data-testid="settings-search-open"
        @click="openSearch"
      >
        <SIcon name="search" />
        <span class="sx-search-label">{{ t("settings.ui.search.placeholder", { shortcut }) }}</span>
      </button>
      <div v-else class="sx-search sx-search-field">
        <SIcon name="search" />
        <input
          :ref="(el) => (searchInputEl = el as HTMLInputElement | null)"
          v-model="searchQuery"
          type="text"
          spellcheck="false"
          autocomplete="off"
          :placeholder="t('settings.ui.search.label')"
          :aria-label="t('settings.ui.search.label')"
          data-testid="settings-search-input"
          @keydown="onSearchKeydown"
        />
        <button
          type="button"
          class="sx-search-clear"
          :title="t('settings.search.close')"
          :aria-label="t('settings.search.close')"
          @click="closeSearch"
        >
          <SIcon name="close" />
        </button>
      </div>

      <template v-for="(section, index) in sections" :key="section.id">
        <div v-if="section.heading" class="sx-nav-sec">{{ t(`settings.ui.nav.${section.heading}`) }}</div>
        <div v-else-if="index > 0" class="sx-nav-rule"></div>

        <template v-for="page in section.pages" :key="page">
          <div class="sx-nav-row">
            <button
              type="button"
              class="sx-nav-item"
              :class="{
                active: selected(page),
                open: route.page === page,
                'has-children': childrenOf(page, limits).length > 0,
              }"
              :aria-current="selected(page) ? 'page' : undefined"
              :data-testid="`nav-${page}`"
              :title="pageTitle(page)"
              @click="go({ page, child: '' })"
            >
              <span class="sx-tile" :data-tone="PAGE_TILES[page].tone"><SIcon :name="PAGE_TILES[page].icon" /></span>
              <span class="sx-nav-label">{{ pageTitle(page) }}</span>
              <span v-if="status.counts[page]" class="sx-nav-badge" :data-testid="`nav-count-${page}`">{{
                status.counts[page]
              }}</span>
              <span
                v-else-if="status.attention[page]"
                class="sx-nav-dot"
                :data-testid="`nav-attention-${page}`"
                :title="page === 'remote' ? t('settings.ui.nav.channelAttention') : undefined"
              ></span>
            </button>
            <button
              v-if="childrenOf(page, limits).length > 0"
              type="button"
              class="sx-nav-fold"
              :class="{ open: isOpen(page) }"
              :aria-expanded="isOpen(page)"
              :aria-label="pageTitle(page)"
              :data-testid="`nav-fold-${page}`"
              @click="toggleFold(page)"
            >
              <SIcon name="chevron" />
            </button>
          </div>
          <div v-if="isOpen(page) && childrenOf(page, limits).length > 0" class="sx-nav-children">
            <button
              v-for="child in childrenOf(page, limits)"
              :key="child"
              type="button"
              class="sx-nav-child"
              :class="{ active: routeEquals(route, { page, child }) }"
              :aria-current="routeEquals(route, { page, child }) ? 'page' : undefined"
              :data-testid="`nav-${page}-${child}`"
              @click="go({ page, child })"
            >
              <BrandBadge :id="child" :label="routeLabel({ page, child }, t)" size="nav" />
              <span class="sx-nav-label">{{ routeLabel({ page, child }, t) }}</span>
              <span
                v-if="status.dots[`${page}/${child}`]"
                class="sx-dot"
                :class="status.dots[`${page}/${child}`]"
                :data-testid="`nav-dot-${page}-${child}`"
              ></span>
            </button>
          </div>
        </template>
      </template>
    </nav>

    <footer class="sx-side-foot">
      <span class="sx-foot-name">AskHuman</span>
      <span v-if="appVersion">v{{ appVersion }}</span>
      <span v-if="updateInfo?.available" class="sx-foot-upd" data-testid="nav-update">{{
        t("settings.ui.nav.updateShort")
      }}</span>
    </footer>
  </aside>
</template>
