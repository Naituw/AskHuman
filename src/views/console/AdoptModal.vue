<script setup lang="ts">
import { computed, onMounted, ref } from "vue";
import { useI18n } from "vue-i18n";
import type { AgentRecord } from "../../lib/types";

const props = defineProps<{ target: AgentRecord; candidates: AgentRecord[] }>();
const emit = defineEmits<{ choose: [supervisor: AgentRecord]; close: [] }>();
const { t } = useI18n();
const dialog = ref<HTMLDialogElement>();
onMounted(() => dialog.value!.showModal());

const eligible = computed(() => {
  const local = props.candidates.filter(a => !a.hostId || a.hostId === "local");
  const byId = new Map(local.map(a => [a.sessionId, a]));
  return local.filter(candidate => {
    if (candidate.silent || candidate.state === "ended") return false;
    const seen = new Set([props.target.sessionId]);
    let current: AgentRecord | undefined = candidate;
    while (current) {
      if (seen.has(current.sessionId)) return false;
      seen.add(current.sessionId);
      current = current.supervisorSessionId ? byId.get(current.supervisorSessionId) : undefined;
    }
    return true;
  });
});
</script>

<template>
  <dialog ref="dialog" aria-labelledby="adopt-title" @cancel.prevent="emit('close')" @click.self="emit('close')">
    <section>
      <h2 id="adopt-title">{{ t("console.supervision.choose", { name: target.title || target.sessionId }) }}</h2>
      <div v-if="eligible.length" class="choices">
        <button v-for="a in eligible" :key="a.sessionId" type="button" @click="emit('choose', a)">
          <span>{{ a.title || a.sessionId }}</span>
          <small>{{ t('agents.kind.' + a.kind) }} {{ a.sessionId.slice(0, 8) }}</small>
        </button>
      </div>
      <p v-else>{{ t("console.supervision.empty") }}</p>
      <button class="ws-btn" type="button" @click="emit('close')">{{ t("console.supervision.cancel") }}</button>
    </section>
  </dialog>
</template>

<style scoped>
dialog {
  margin: auto; padding: 0; width: min(400px, 90vw); border: none; border-radius: 14px;
  background: var(--ws-paper); color: var(--text-primary); box-shadow: 0 12px 48px #0003;
}
dialog::backdrop { background: #0003; }
section { display: grid; gap: 14px; padding: 18px; }
h2 { margin: 0; font-size: 15px; overflow-wrap: anywhere; }
.choices { max-height: 50vh; overflow: auto; }
.choices button {
  display: flex; align-items: center; justify-content: space-between; gap: 10px;
  width: 100%; padding: 9px; border: none; border-radius: 7px; background: transparent;
  color: inherit; font: inherit; text-align: left; cursor: pointer; outline-offset: -2px;
}
.choices button:hover { background: var(--ws-hover); }
span { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
small, p { color: var(--text-secondary); }
small { flex: none; }
.ws-btn { justify-self: end; }
</style>
