<script setup lang="ts">
// The bar over the page. A sub-page shows where it is, with the way back one click away ("Agents ›
// Claude Code"); any other page shows its name here once its own head has scrolled out of sight. At the
// right a quiet "saved" appears for a moment after every change, since nothing in this window has a
// save button. The bar is also where a macOS window is dragged by.
import { computed } from "vue";
import { useI18n } from "vue-i18n";
import { useSettingsContext } from "./context";
import { pageLabelKey, routeLabel } from "./navLabels";
import SIcon from "./shell/SIcon.vue";

const props = defineProps<{
  /** The page has scrolled under the bar. */
  scrolled: boolean;
  /** A change was just saved. */
  saved: boolean;
  /** The search results are showing instead of a page. */
  searching: boolean;
  dragRegion: "" | null;
}>();
const { t } = useI18n();
const { route, navigate } = useSettingsContext();

const isChild = computed(() => route.value.child !== "");
const parent = computed(() => t(pageLabelKey(route.value.page)));
const current = computed(() => routeLabel(route.value, t));
const title = computed(() => (props.searching ? t("settings.ui.search.title") : current.value));
</script>

<template>
  <header class="sx-bar" :class="{ scrolled }" :data-tauri-drag-region="dragRegion" data-testid="settings-bar">
    <nav v-if="isChild && !searching" class="sx-crumb" :aria-label="t('settings.ui.breadcrumb')">
      <button
        type="button"
        class="sx-crumb-parent"
        data-testid="crumb-parent"
        @click="navigate({ page: route.page, child: '' })"
      >
        {{ parent }}
      </button>
      <span class="sx-crumb-sep"><SIcon name="chevron" /></span>
      <span class="sx-crumb-current">{{ current }}</span>
    </nav>
    <span v-else class="sx-bar-title" :class="{ always: searching }" aria-hidden="true" data-testid="bar-title">{{
      title
    }}</span>
    <span class="sx-bar-saved" :class="{ on: saved }" :aria-hidden="!saved" role="status" data-testid="saved-note">
      <SIcon name="check" />{{ t("settings.ui.saved") }}
    </span>
  </header>
</template>
