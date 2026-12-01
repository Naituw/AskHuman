<script setup lang="ts">
import { providePopupContexts, type PopupContexts } from "./context";

defineOptions({ inheritAttrs: false });
const props = defineProps<{ contexts: PopupContexts }>();

// Key every provider by request ID. Descendants destructure injected refs in setup and would
// keep reading the previous member's refs if this instance were reused for a different member.
providePopupContexts(props.contexts);
</script>

<template>
  <slot />
</template>
