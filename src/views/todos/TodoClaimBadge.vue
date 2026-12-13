<script setup lang="ts">
import { computed } from "vue";
import { useI18n } from "vue-i18n";
import BrandBadge from "../setup/BrandBadge.vue";
import { hasAgentBadge, resolveAgentBadgeId } from "../setup/brandBadges";

const props = defineProps<{ agent: string }>();
const { t } = useI18n();
const known = computed(() => hasAgentBadge(props.agent));
const id = computed(() => resolveAgentBadgeId(props.agent));
const label = computed(() => t("popup.todos.claimedBy", {
  agent: known.value ? t(`agents.kind.${id.value}`) : props.agent,
}));
</script>

<template>
  <span class="todo-claim-badge" data-find-skip :title="label" :aria-label="label">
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
