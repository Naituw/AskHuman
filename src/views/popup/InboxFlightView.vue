<script setup lang="ts">
import { onBeforeUnmount, onMounted, ref } from "vue";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { invoke } from "@tauri-apps/api/core";
import { isMac } from "../../lib/platform";
import { flightDuration, flyOutDuration, type ArrivalEnd, type ArrivalGeometry } from "./inboxArrival";
import { workspace } from "./inboxWorkspace";
import InboxArrivalNotice from "./InboxArrivalNotice.vue";

type Flight = ArrivalGeometry & { id: string; badge: string };
const notice = ref<InstanceType<typeof InboxArrivalNotice>>();
let plans = new Map<string, Flight>();
const finished = new Set<string>();
let off: UnlistenFn | undefined;
function measure(id: string) {
  const plan = plans.get(id);
  if (!plan) return null;
  if (plan.style === "inPlace") return plan;
  const duration = plan.style === "flyOut" ? flyOutDuration : flightDuration;
  return { ...plan, flyMs: duration(plan.origin, plan.target) };
}
function takeoff(id: string) {
  void workspace({ kind: "peekShow", id });
}
function covered(id: string) {
  return invoke<boolean>("popup_flight_covered", { id }).catch(() => false);
}
function play() {
  if (document.hidden) return;
  for (const { id, badge } of plans.values()) {
    if (!finished.has(id)) void notice.value?.play(id, badge);
  }
}
function finish(id: string, reason: ArrivalEnd) {
  if (!plans.has(id)) return;
  // Another plan can arrive before native has removed this id from the live set.
  finished.add(id);
  void workspace({ kind: "flightEnded", id, landed: reason === "landed" });
}
onMounted(async () => {
  document.addEventListener("visibilitychange", play);
  off = await listen<Flight[]>("popup-flight-plan", ({ payload }) => {
    const previous = plans;
    plans = new Map(payload.map(plan => [plan.id, plan]));
    for (const id of previous.keys()) {
      if (plans.has(id)) continue;
      finished.delete(id);
      notice.value?.cancel(id);
    }
    play();
  });
  await workspace({ kind: "flightReady" });
});
onBeforeUnmount(() => {
  off?.();
  document.removeEventListener("visibilitychange", play);
});
</script>

<template>
  <InboxArrivalNotice ref="notice" :measure="measure" :takeoff="takeoff" :covered="isMac ? covered : undefined" @settled="finish" />
</template>
