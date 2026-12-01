<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref } from "vue";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { createPopupContexts } from "./popup/context";
import type { PopupScope } from "./popup/usePopupCore";
import PopupRegions from "./popup/PopupRegions.vue";

const props = defineProps<{ scope?: PopupScope }>();
const contexts = createPopupContexts(props.scope);
const { ctx } = contexts;
defineExpose({ ctx });

const id = computed(() => props.scope?.requestId ?? ctx.request.value?.id ?? ctx.confirmRequest.value?.id ?? "");
const members = computed(() => [{ id: id.value, contexts, scope: props.scope }]);

const updating = ref(false);
let connectionListener: UnlistenFn | undefined;
let disposed = false;
onMounted(async () => {
  if (props.scope) return;
  const unlisten = await listen<boolean>("popup-connection", event => {
    updating.value = event.payload;
  });
  if (disposed) unlisten();
  else connectionListener = unlisten;
});
onBeforeUnmount(() => {
  disposed = true;
  connectionListener?.();
});
</script>

<template>
  <PopupRegions :members="members" :representative-id="id" :updating="updating" />
</template>
