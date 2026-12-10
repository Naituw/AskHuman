<script setup lang="ts">
// The banner at the top of the page while the Agent question of the setup wizard is open
// (docs/specs/onboarding.md D2, D15, D17): "Open wizard" starts it, the close button counts as
// skipping the Agent step.
import { useI18n } from "vue-i18n";
import { openSetup } from "../../lib/ipc";
import { useSettingsContext } from "./context";
import SCallout from "./shell/SCallout.vue";
import SIcon from "./shell/SIcon.vue";

const { t } = useI18n();
const { setupState, dismissSetupBanner } = useSettingsContext();
</script>

<template>
  <SCallout v-if="setupState && !setupState.agentsDecided" tone="info" data-testid="setup-banner">
    {{ t("settings.setup.bannerText") }}
    <template #action>
      <button class="btn btn-primary" type="button" data-testid="setup-banner-open" @click="openSetup('agents')">
        {{ t("settings.setup.bannerOpen") }}
      </button>
      <button
        class="sx-callout-close"
        type="button"
        :title="t('settings.setup.bannerDismiss')"
        :aria-label="t('settings.setup.bannerDismiss')"
        data-testid="setup-banner-dismiss"
        @click="dismissSetupBanner"
      >
        <SIcon name="close" />
      </button>
    </template>
  </SCallout>
</template>
