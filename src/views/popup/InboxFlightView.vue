<script setup lang="ts">
import { onBeforeUnmount, onMounted, ref } from "vue";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import type { ArrivalGeometry } from "./inboxArrival";
import { workspace } from "./inboxWorkspace";
import InboxArrivalNotice from "./InboxArrivalNotice.vue";

type Flight = ArrivalGeometry & { id: string; badge: string };
const notice = ref<InstanceType<typeof InboxArrivalNotice>>();
let plan: Flight | null = null;
let off: UnlistenFn | undefined;
function measure() { return plan; }
function play() {
  // A burst shares one timeline, even if a later arrival changes the badge or destination.
  if (plan && !document.hidden) void notice.value?.play("flight", plan.badge);
}
function finish() {
  if (!plan) return;
  const { id } = plan;
  plan = null;
  void workspace({ kind: "flightEnded", id });
}
onMounted(async () => {
  document.addEventListener("visibilitychange", play);
  off = await listen<Flight | null>("popup-flight-plan", ({ payload }) => {
    plan = payload;
    if (plan) play();
    else notice.value?.clear();
  });
  await workspace({ kind: "flightReady" });
});
onBeforeUnmount(() => {
  off?.();
  document.removeEventListener("visibilitychange", play);
});
</script>

<template>
  <InboxArrivalNotice ref="notice" :measure="measure" @settled="finish" />
</template>
