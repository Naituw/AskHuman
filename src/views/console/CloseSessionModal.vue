<script setup lang="ts">
import { computed, onMounted, ref } from "vue";
import { useI18n } from "vue-i18n";
import type { AgentCloseCapability, AgentRecord } from "../../lib/types";

export type CloseTarget = Pick<AgentRecord, "kind" | "sessionId" | "title"> & AgentCloseCapability;

const props = defineProps<{ target: CloseTarget }>();
const emit = defineEmits<{ confirm: [target: CloseTarget]; cancel: [] }>();
const { t } = useI18n();
const dialog = ref<HTMLDialogElement>();
onMounted(() => dialog.value!.showModal());

const message = computed(() => {
  if (props.target.confirmReason === "humanOwned") return t("console.supervision.closeConfirmHumanOwned");
  return t(props.target.closesPane ? "console.supervision.closeConfirmWorkingPane" : "console.supervision.closeConfirmWorking");
});
</script>

<template>
  <dialog ref="dialog" aria-labelledby="close-title" aria-describedby="close-target close-reason"
    @cancel.prevent="emit('cancel')" @click.self="emit('cancel')">
    <section>
      <h2 id="close-title">{{ t("console.supervision.closeConfirmTitle") }}</h2>
      <strong id="close-target">{{ target.title || target.sessionId }}</strong>
      <p id="close-reason">{{ message }}</p>
      <footer>
        <button class="ws-btn" type="button" autofocus @click="emit('cancel')">{{ t("console.supervision.closeCancel") }}</button>
        <button class="ws-btn primary" type="button" data-testid="console-close-confirm" @click="emit('confirm', target)">
          {{ t("console.supervision.closeConfirmAction") }}
        </button>
      </footer>
    </section>
  </dialog>
</template>

<style scoped>
dialog {
  margin: auto; padding: 0; width: min(400px, 90vw); border: none; border-radius: 14px;
  background: var(--ws-paper); color: var(--text-primary); box-shadow: 0 12px 48px #0003;
}
dialog::backdrop { background: #0003; }
section { display: grid; gap: 10px; padding: 18px; font-size: 13px; overflow-wrap: anywhere; }
h2 { margin: 0; font-size: 15px; }
p { margin: 0; line-height: 1.5; color: var(--text-secondary); }
footer { display: flex; justify-content: end; gap: 8px; margin-top: 6px; }
</style>
