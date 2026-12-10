<script setup lang="ts">
// Labs: features still being tried out. The master switch is always here, at the top; the features
// are listed while it is on (or while a link has brought the window to one of them, as the todo
// window's "enable iCloud sync" does). The iOS App channel graduated long ago and lives under
// Remote control (docs/specs/ios-setup-experience.md §10).
import { computed } from "vue";
import { useI18n } from "vue-i18n";
import { useSettingsContext } from "../context";
import AgentNotesCard from "../AgentNotesCard.vue";
import SGroup from "../shell/SGroup.vue";
import SPageHead from "../shell/SPageHead.vue";
import SRow from "../shell/SRow.vue";
import SSwitch from "../shell/SSwitch.vue";
import TodoSyncCard from "../TodoSyncCard.vue";

const { t } = useI18n();
const ctx = useSettingsContext();
const { persist, jumpElement } = ctx;
// The window renders its pages once the config has loaded.
const config = computed(() => ctx.config.value!);
const listed = computed(() => config.value.experimental.enabled || jumpElement.value !== "");
</script>

<template>
  <SPageHead :title="t('settings.ui.nav.labs')" :sub="t('settings.ui.labs.sub')" />

  <SGroup id="labs-master">
    <SRow :title="t('settings.experimental.enableLabel')" :desc="t('settings.experimental.enableHint')">
      <SSwitch
        v-model="config.experimental.enabled"
        :label="t('settings.experimental.enableLabel')"
        testid="labs-master-switch"
        @change="persist"
      />
    </SRow>
  </SGroup>

  <template v-if="listed">
    <SGroup id="labs-features" :title="t('settings.ui.labs.features')">
      <AgentNotesCard />
    </SGroup>
    <TodoSyncCard />
  </template>
  <p v-else class="sx-empty" data-testid="labs-empty">{{ t("settings.ui.labs.empty") }}</p>
</template>
