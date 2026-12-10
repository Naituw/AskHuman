<script setup lang="ts">
// A capability of an integrated Agent that can be switched on or off (the end-of-turn check, the
// permission handover, lifecycle tracking, delegated runs) as a row: its name, whether it is set up,
// and the switch; when what is installed is behind, an "Update" brings it up to date first. What cannot
// be explained in a line (a conflict with another handler) goes under the row.
import { useI18n } from "vue-i18n";
import SPill from "./shell/SPill.vue";
import SRow from "./shell/SRow.vue";
import SSwitch from "./shell/SSwitch.vue";

const props = withDefaults(
  defineProps<{
    id?: string;
    title: string;
    desc?: string;
    /** The long print of the capability, shown by the "i" after the name. */
    tip?: string;
    /** `configured`: set up; `notConfigured`: not yet; `unsupported`: this Agent cannot; none: no state shown. */
    state?: "configured" | "notConfigured" | "unsupported" | "none";
    enabled?: boolean;
    /** Whether there is a switch (an unsupported capability has none). */
    switchable?: boolean;
    outdated?: boolean;
    busy?: boolean;
  }>(),
  { state: "none", enabled: false, switchable: true, outdated: false, busy: false },
);
const emit = defineEmits<{ toggle: [value: boolean]; update: [] }>();
const { t } = useI18n();
</script>

<template>
  <SRow :id="id" class="agent-row" :title="title" :desc="desc" :tip="tip">
    <SPill v-if="props.state !== 'none'" :tone="props.state === 'configured' ? 'ok' : 'muted'" dot flat>{{
      props.state === "unsupported"
        ? t("settings.integration.capabilityUnsupported")
        : props.state === "configured"
          ? t("settings.integration.configured")
          : t("settings.integration.notConfigured")
    }}</SPill>
    <button v-if="outdated" class="btn btn-update" type="button" :disabled="busy" @click="emit('update')">
      <span class="dot-update"></span>{{ t("settings.integration.update") }}
    </button>
    <SSwitch
      v-if="switchable"
      :model-value="enabled"
      :disabled="busy"
      :label="title"
      @change="(value: boolean) => emit('toggle', value)"
    />
    <template v-if="$slots.below" #below><slot name="below" /></template>
  </SRow>
</template>
