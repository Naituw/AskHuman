<script setup lang="ts">
// Labs: features still being tried out. The master switch is always here, at the top; the features
// are listed while it is on (or while a link has brought the window to one of them, as the todo
// window's "enable iCloud sync" does). The iOS App channel graduated long ago and lives under
// Remote control (docs/specs/ios-setup-experience.md §10).
import { invoke } from "@tauri-apps/api/core";
import { computed } from "vue";
import { useI18n } from "vue-i18n";
import { useSettingsContext } from "../context";
import AgentNotesCard from "../AgentNotesCard.vue";
import InboxOptions from "../InboxOptions.vue";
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
  <SPageHead :title="t('settings.ui.nav.labs')" />

  <SGroup id="labs-master">
    <SRow :title="t('settings.experimental.enableLabel')">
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
      <SRow id="persistent-inbox" :title="t('settings.experimental.inboxTitle')" :tip="t('settings.experimental.inboxDesc')">
        <button v-if="config.experimental.persistentInbox" class="btn" @click="invoke('open_inbox')">{{ t('settings.experimental.openInbox') }}</button>
        <SSwitch v-model="config.experimental.persistentInbox" :label="t('settings.experimental.inboxTitle')"
          testid="persistent-inbox" @change="persist" />
      </SRow>
      <InboxOptions v-if="config.experimental.persistentInbox" />
      <AgentNotesCard />
    </SGroup>
    <TodoSyncCard />
  </template>
</template>
