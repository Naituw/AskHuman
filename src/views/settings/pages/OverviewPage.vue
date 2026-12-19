<script setup lang="ts">
// The overview: what needs you (an Agent whose integration is out of date, a channel that is
// broken or half set up, an update), the state of the four things the app does, and the two
// actions people look for first (the test popup, the setup wizard). What it claims is worked out
// in overview.ts from the same verdicts the sidebar shows, so the two never disagree.
import { computed } from "vue";
import { useI18n } from "vue-i18n";
import { openSetup, openTestPopup } from "../../../lib/ipc";
import { primaryShortcutLabel } from "../../../lib/platform";
import BrandBadge from "../../setup/BrandBadge.vue";
import { useSettingsContext } from "../context";
import { PAGE_TILES } from "../navLabels";
import { buildOverview, type PendingItem } from "../overview";
import SCallout from "../shell/SCallout.vue";
import SGroup from "../shell/SGroup.vue";
import SIcon from "../shell/SIcon.vue";
import SPageHead from "../shell/SPageHead.vue";
import SRow from "../shell/SRow.vue";

const { t } = useI18n();
const ctx = useSettingsContext();
const {
  limits,
  modes,
  modeReadError,
  modeBusy,
  piVersionLoading,
  modeLoading,
  secretsReady,
  channelCardState,
  channelIssueText,
  setupState,
  updateInfo,
  appVersion,
  navigate,
  openTarget,
  updateAgent,
  enableLoginItem,
  loginItemBusy,
} = ctx;
// The window renders its pages once the config has loaded.
const config = computed(() => ctx.config.value!);

async function testPopup() {
  if (await ctx.flushSettings()) await openTestPopup();
}

const overview = computed(() =>
  buildOverview({
    t,
    config: config.value,
    limits: limits.value,
    modes: modes.value,
    modeReadError: modeReadError.value,
    piVersionLoading: piVersionLoading.value,
    modeLoading: modeLoading.value,
    channelState: channelCardState,
    channelIssue: channelIssueText,
    setup: setupState.value,
    update: updateInfo.value
      ? { available: updateInfo.value.available, latestVersion: updateInfo.value.latestVersion }
      : null,
    appVersion: appVersion.value,
    submitShortcut:
      (config.value.general.popupSubmitKey ?? "cmdEnter") === "enter" ? "Enter" : primaryShortcutLabel("enter"),
  }),
);

function busy(item: PendingItem): boolean {
  const action = item.action;
  if (action.kind === "update-agent") return modeBusy.value[action.agent] === true;
  if (action.kind === "enable-login-item") return loginItemBusy.value;
  return false;
}

function run(item: PendingItem) {
  const action = item.action;
  switch (action.kind) {
    case "update-agent":
      void updateAgent(action.agent);
      return;
    case "go":
      void openTarget({ route: action.route, element: action.element ?? "", action: "" });
      return;
    case "enable-login-item":
      void enableLoginItem();
      return;
  }
}
</script>

<template>
  <SPageHead :title="t('settings.ui.nav.overview')" />

  <SGroup
    v-if="overview.pending.length > 0"
    id="overview-pending"
    :title="`${t('settings.ui.overview.pending')} · ${overview.pending.length}`"
    data-testid="overview-pending"
  >
    <SRow
      v-for="item in overview.pending"
      :key="item.key"
      :title="item.title"
      :desc="item.sub"
      :data-testid="`pending-${item.key}`"
    >
      <template #lead>
        <BrandBadge v-if="item.visual.type === 'badge'" :id="item.visual.id" :label="item.title" size="row" />
        <span v-else class="sx-tile" :data-tone="PAGE_TILES[item.visual.page].tone">
          <SIcon :name="PAGE_TILES[item.visual.page].icon" />
        </span>
      </template>
      <button
        class="btn"
        :class="{ 'btn-primary': item.primary }"
        type="button"
        :disabled="busy(item)"
        :data-testid="`pending-action-${item.key}`"
        @click="run(item)"
      >
        {{ item.actionLabel }}
      </button>
    </SRow>
  </SGroup>
  <SCallout v-else-if="secretsReady && (modeLoading.size === 0 || limits.everydayIntegrationsReadOnly)" tone="ok" data-testid="overview-all-good">
    <strong>{{ t("settings.ui.overview.allGood") }}</strong>
  </SCallout>

  <SGroup id="overview-status" :title="t('settings.ui.overview.status')" bare>
    <div class="sx-stats">
      <button
        v-for="tile in overview.tiles"
        :key="tile.key"
        type="button"
        class="sx-stat"
        :data-testid="`status-${tile.key}`"
        @click="navigate(tile.route)"
      >
        <span class="sx-stat-head">
          <span class="sx-tile sm" :data-tone="PAGE_TILES[tile.route.page].tone">
            <SIcon :name="PAGE_TILES[tile.route.page].icon" />
          </span>
          <span class="sx-stat-label">{{ tile.label }}</span>
        </span>
        <span class="sx-stat-value">
          <span v-if="tile.tone" class="sx-stat-dot" :class="tile.tone"></span>{{ tile.value }}
        </span>
        <span class="sx-stat-sub">{{ tile.sub }}</span>
      </button>
    </div>
  </SGroup>

  <SGroup id="overview-quick" :title="t('settings.ui.overview.quick')">
    <SRow id="test-popup" :title="t('settings.popupBehavior.testPopup')">
      <button class="btn btn-icon-text" type="button" data-testid="overview-test-popup"
        :disabled="!config.channels.popup.enabled"
        :title="!config.channels.popup.enabled ? t('settings.popupBehavior.testPopupDisabled') : undefined"
        @click="testPopup">
        <SIcon name="play" />{{ t("settings.ui.overview.testPopupAction") }}
      </button>
    </SRow>
    <SRow
      id="setup-wizard"
      :title="t('settings.setup.cardTitle')"
      :tip="t('settings.setup.cardDesc')"
      data-testid="setup-card"
    >
      <button class="btn" type="button" data-testid="setup-card-open" @click="openSetup()">
        {{ t("settings.setup.cardOpen") }}
      </button>
    </SRow>
  </SGroup>
</template>
