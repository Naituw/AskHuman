<script setup lang="ts">
import { useI18n } from "vue-i18n";
import type { AgentKind, SupervisorInboxItem } from "../../lib/types";

defineProps<{ items: SupervisorInboxItem[]; busy?: boolean }>();
const emit = defineEmits<{
  selectChild: [kind: AgentKind, sessionId: string];
  overrideRequest: [requestId: string];
}>();
const { t } = useI18n();
</script>

<template>
  <section v-if="items.length" class="ws-card supervisor-inbox">
    <h2>
      <svg viewBox="0 0 24 24" aria-hidden="true">
        <path d="M3 13 6 5h12l3 8v5a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2zM3 13h5l2 3h4l2-3h5" />
      </svg>
      {{ t("console.supervision.inbox") }}
    </h2>
    <article v-for="item in items" :key="item.requestId">
      <header>
        <strong>{{ item.childTitle || item.childSessionId.slice(0, 8) }}</strong>
        {{ t('agents.kind.' + item.childKind) }}
        <code>{{ item.requestId }}</code>
        <span>
          {{ item.kind }}
          <template v-if="item.kind === 'whatsNext' && item.maxReworkRounds != null">
            {{ t("console.supervision.round", { round: item.reworkRound ?? 0, max: item.maxReworkRounds }) }}
          </template>
        </span>
      </header>
      <p v-if="item.message">{{ item.message }}</p>
      <div v-for="q in item.questions" :key="q.index">
        {{ q.index }}. {{ q.question }}
        <div class="options">
          <span v-for="(option, i) in q.options" :key="i" :class="{ recommended: option.recommended }">
            {{ i + 1 }}. {{ option.label }}
            <small v-if="option.recommended">{{ t("console.supervision.recommended") }}</small>
          </span>
        </div>
      </div>
      <footer>
        <button type="button" class="ws-btn" @click="emit('selectChild', item.childKind, item.childSessionId)">
          {{ t("console.supervision.viewChild") }}
        </button>
        <button type="button" class="ws-btn" :disabled="busy" @click="emit('overrideRequest', item.requestId)">
          {{ t("console.supervision.answer") }}
        </button>
      </footer>
    </article>
  </section>
</template>

<style scoped>
.supervisor-inbox { margin-bottom: 14px; padding: 0 14px; overflow-wrap: anywhere; font-size: 13px; }
h2, header, footer, .options { display: flex; flex-wrap: wrap; align-items: center; gap: 6px; }
h2 { margin: 0; padding: 12px 0; font-size: 13px; }
svg {
  width: 16px; height: 16px; stroke: currentColor; stroke-width: 1.75; fill: none;
  stroke-linecap: round; stroke-linejoin: round;
}
article { display: grid; gap: 8px; padding: 12px 0; border-top: 1px solid var(--ws-rule); }
header { color: var(--text-secondary); font-size: 12px; }
strong { color: var(--text-primary); font-size: 13px; }
code, span { background: var(--ws-hover); border-radius: 6px; padding: 2px 6px; font-size: 11px; }
code { font-family: ui-monospace, monospace; }
p { margin: 0; white-space: pre-wrap; display: -webkit-box; -webkit-line-clamp: 3; -webkit-box-orient: vertical; overflow: hidden; }
.options { margin-top: 4px; }
.recommended { background: var(--ok-bg, color-mix(in srgb, var(--rec-badge-fg) 12%, transparent)); color: var(--rec-badge-fg); }
small { font-weight: 600; }
footer { justify-content: flex-end; }
</style>
