<script setup lang="ts">
// The extra directories an Agent is also integrated into (a second profile of the same Agent, an
// isolated Antigravity directory). A group of the Agent's page, or, when `bare`, a header row and the
// rows under it for a card that already exists (the page's advanced options). The rows themselves
// are AgentProfileRows; this owns the title, the explanation and whether the add form is open.
import { computed, ref } from "vue";
import { useI18n } from "vue-i18n";
import type { AgentId, DiscoveredProfileInfo, ExtraProfileStatus } from "../../lib/types";
import AgentProfileRows from "./AgentProfileRows.vue";
import SGroup from "./shell/SGroup.vue";
import SInfo from "./shell/SInfo.vue";
import SRow from "./shell/SRow.vue";

const props = defineProps<{
  agent: AgentId;
  profiles: ExtraProfileStatus[];
  discovered: DiscoveredProfileInfo[];
  busy: boolean;
  bare?: boolean;
}>();

const emit = defineEmits<{
  (e: "add", root: string, label?: string, source?: "discovered" | "manual"): void;
  (e: "toggle", id: string, enabled: boolean, detach?: boolean): void;
  (e: "remove", id: string, detach?: boolean): void;
  (e: "sync", id: string): void;
  (e: "dismiss", root: string): void;
  (e: "reveal", id: string): void;
}>();

const { t } = useI18n();
const adding = ref(false);
const hint = computed(() =>
  t(props.agent === "antigravity" ? "settings.integration.profiles.antigravityHint" : "settings.integration.profiles.hint"),
);
</script>

<template>
  <SGroup v-if="!bare" :id="`agent-profiles-${agent}`" :data-testid="`agent-profiles-${agent}`">
    <template #title>
      {{ t("settings.integration.profiles.title") }}
      <SInfo :text="hint" />
    </template>
    <template #action>
      <button
        type="button"
        class="btn"
        :disabled="busy"
        :data-testid="`agent-profile-add-toggle-${agent}`"
        @click="adding = !adding"
      >
        {{ adding ? t("common.cancel") : t("settings.integration.profiles.addButton") }}
      </button>
    </template>
    <AgentProfileRows
      :agent="agent"
      :profiles="profiles"
      :discovered="discovered"
      :busy="busy"
      :adding="adding"
      @add="(root, label, source) => emit('add', root, label, source)"
      @toggle="(id, enabled, detach) => emit('toggle', id, enabled, detach)"
      @remove="(id, detach) => emit('remove', id, detach)"
      @sync="(id) => emit('sync', id)"
      @dismiss="(root) => emit('dismiss', root)"
      @reveal="(id) => emit('reveal', id)"
      @added="adding = false"
    />
  </SGroup>

  <template v-else>
    <SRow
      :id="`agent-profiles-${agent}`"
      :title="t('settings.integration.profiles.title')"
      :tip="hint"
      :data-testid="`agent-profiles-${agent}`"
    >
      <button
        type="button"
        class="btn"
        :disabled="busy"
        :data-testid="`agent-profile-add-toggle-${agent}`"
        @click="adding = !adding"
      >
        {{ adding ? t("common.cancel") : t("settings.integration.profiles.addButton") }}
      </button>
    </SRow>
    <AgentProfileRows
      :agent="agent"
      :profiles="profiles"
      :discovered="discovered"
      :busy="busy"
      :adding="adding"
      @add="(root, label, source) => emit('add', root, label, source)"
      @toggle="(id, enabled, detach) => emit('toggle', id, enabled, detach)"
      @remove="(id, detach) => emit('remove', id, detach)"
      @sync="(id) => emit('sync', id)"
      @dismiss="(root) => emit('dismiss', root)"
      @reveal="(id) => emit('reveal', id)"
      @added="adding = false"
    />
  </template>
</template>
