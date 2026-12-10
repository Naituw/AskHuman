<script setup lang="ts">
// The search results, in place of the page while something is typed: one row per hit with the tile
// (or brand badge) of the place it lives in, its name, and the trail to it. ↑↓ and Enter work from the
// search field in the sidebar; a click opens a hit the same way.
import { useI18n } from "vue-i18n";
import BrandBadge from "../setup/BrandBadge.vue";
import { useSettingsContext } from "./context";
import { PAGE_TILES } from "./navLabels";
import SIcon from "./shell/SIcon.vue";

const { t } = useI18n();
const { searchQuery, searchResults, searchSelected, gotoSearchResult } = useSettingsContext();
</script>

<template>
  <div data-testid="settings-search-results">
    <header class="sx-head">
      <div class="sx-head-line">
        <h1>{{ t("settings.ui.search.title") }}</h1>
      </div>
      <p class="sx-head-sub">
        {{ t("settings.ui.search.count", { query: searchQuery.trim(), n: searchResults.length }, searchResults.length) }}
      </p>
    </header>
    <div v-if="searchResults.length > 0" class="sx-card sx-results" role="listbox">
      <button
        v-for="(hit, index) in searchResults"
        :key="`${hit.route.page}/${hit.route.child}#${hit.element}`"
        type="button"
        class="sx-hit"
        :class="{ selected: index === searchSelected }"
        role="option"
        :aria-selected="index === searchSelected"
        data-testid="settings-search-hit"
        @mouseenter="searchSelected = index"
        @click="gotoSearchResult(hit)"
      >
        <BrandBadge v-if="hit.route.child" :id="hit.route.child" :label="hit.crumb" size="list" />
        <span v-else class="sx-tile" :data-tone="PAGE_TILES[hit.route.page].tone">
          <SIcon :name="PAGE_TILES[hit.route.page].icon" />
        </span>
        <span class="sx-hit-main">
          <span class="sx-hit-title">{{ hit.title }}</span>
          <span class="sx-hit-crumb">{{ hit.crumb }}</span>
        </span>
        <SIcon class="sx-chev" name="chevron" />
      </button>
    </div>
    <p v-else class="sx-empty" data-testid="settings-search-empty">{{ t("settings.search.empty") }}</p>
  </div>
</template>
