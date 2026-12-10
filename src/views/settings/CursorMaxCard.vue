<script setup lang="ts">
// Max mode for Cursor tasks (spec cursor-max-control §6), on the Cursor page: the policy, the plan
// type, and what Cursor's own data says about the plan (read-only). Few people need it, so it is
// one folded line until opened (a jump to the card, a search hit for example, opens it).
import { computed, onMounted, ref } from "vue";
import { useI18n } from "vue-i18n";
import { agentTaskCursorPlan } from "../../lib/ipc";
import { useSettingsContext } from "./context";
import SAdvanced from "./shell/SAdvanced.vue";
import SGroup from "./shell/SGroup.vue";
import SRow from "./shell/SRow.vue";
import { SETTINGS_REVEAL_EVENT } from "./targetAction";

const { t } = useI18n();
const ctx = useSettingsContext();
const { persist } = ctx;
const fold = ref<InstanceType<typeof SAdvanced> | null>(null);
// 父组件仅在 config 加载后渲染本卡片，这里可安全断言非空。
const config = computed(() => ctx.config.value!);

/** `null` while the local data is being read. */
const detected = ref<"legacy" | "token-based" | "unknown" | null>(null);

const detectedLabel = computed(() => {
  switch (detected.value) {
    case "legacy":
      return t("settings.cursorMax.detectedLegacy");
    case "token-based":
      return t("settings.cursorMax.detectedTokenBased");
    case "unknown":
      return t("settings.cursorMax.detectedUnknown");
    default:
      return t("settings.cursorMax.detectedLoading");
  }
});

onMounted(async () => {
  try {
    detected.value = await agentTaskCursorPlan();
  } catch (err) {
    console.warn("cursor plan detection failed", err);
    detected.value = "unknown";
  }
});
</script>

<template>
  <SGroup id="cursor-max" data-testid="cursor-max-card" @[SETTINGS_REVEAL_EVENT]="fold?.reveal()">
    <SAdvanced ref="fold" :title="t('settings.ui.agent.maxMode')">
      <SRow
        :title="t('settings.cursorMax.policy')"
        :desc="
          config.agentTasks.cursorMax.policy === 'inherit'
            ? t('settings.integration.brief.maxPolicyInherit')
            : t('settings.integration.brief.maxPolicyOff')
        "
        :tip="`${t('settings.cursorMax.description')}\n${
          config.agentTasks.cursorMax.policy === 'inherit'
            ? t('settings.cursorMax.policyInheritDesc')
            : t('settings.cursorMax.policyEnforceOffDesc')
        }`"
      >
        <select
          v-model="config.agentTasks.cursorMax.policy"
          class="select"
          data-testid="cursor-max-policy"
          :aria-label="t('settings.cursorMax.policy')"
          @change="persist"
        >
          <option value="enforce-off">{{ t("settings.cursorMax.policyEnforceOff") }}</option>
          <option value="inherit">{{ t("settings.cursorMax.policyInherit") }}</option>
        </select>
      </SRow>
      <SRow :title="t('settings.cursorMax.plan')" :tip="t('settings.cursorMax.planHint')">
        <template #desc>
          <span data-testid="cursor-max-detected">{{ t("settings.cursorMax.detected", { plan: detectedLabel }) }}</span>
        </template>
        <select
          v-model="config.agentTasks.cursorMax.plan"
          class="select"
          data-testid="cursor-max-plan"
          :aria-label="t('settings.cursorMax.plan')"
          @change="persist"
        >
          <option value="auto">{{ t("settings.cursorMax.planAuto") }}</option>
          <option value="legacy">{{ t("settings.cursorMax.planLegacy") }}</option>
          <option value="token-based">{{ t("settings.cursorMax.planTokenBased") }}</option>
        </select>
      </SRow>
    </SAdvanced>
  </SGroup>
</template>
