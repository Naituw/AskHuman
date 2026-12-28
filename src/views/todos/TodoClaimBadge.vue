<script setup lang="ts">
import { computed } from "vue";
import { useI18n } from "vue-i18n";
import { absoluteTimeLabel } from "../../lib/relativeTime";
import BrandBadge from "../setup/BrandBadge.vue";
import { hasAgentBadge, resolveAgentBadgeId } from "../setup/brandBadges";

const props = defineProps<{ agent: string; leaseUntilMs?: number }>();
const { t } = useI18n();
const known = computed(() => hasAgentBadge(props.agent));
const id = computed(() => resolveAgentBadgeId(props.agent));
const agentName = computed(() => known.value ? t(`agents.kind.${id.value}`) : props.agent);
const label = computed(() => t("popup.todos.claimedBy", { agent: agentName.value }));
const title = computed(() =>
  props.leaseUntilMs === undefined
    ? label.value
    : t("todosWin.claimedTitle", { agent: agentName.value, time: absoluteTimeLabel(props.leaseUntilMs) })
);
</script>

<template>
  <span class="todo-claim-badge" data-find-skip :title="title" :aria-label="label">
    <BrandBadge v-if="known" :id="id" size="chip" />
    {{ known ? t("popup.todos.inProgress") : label }}
  </span>
</template>

<style scoped>
.todo-claim-badge {
  display: inline-flex;
  align-items: center;
  flex: none;
  gap: 4px;
  padding: 1px 6px;
  border-radius: 5px;
  background: color-mix(in srgb, var(--accent) 14%, transparent);
  color: var(--accent);
  font-size: 11px;
  font-weight: 600;
  line-height: 16px;
  vertical-align: top;
}
</style>
