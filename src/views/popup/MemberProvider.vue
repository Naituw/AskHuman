<script setup lang="ts">
import type { AttachmentPanelContext } from "./attachmentPanelContext";
import { providePopupContexts, type PopupContexts } from "./context";

defineOptions({ inheritAttrs: false });
const props = defineProps<{ contexts: PopupContexts; attachmentPanel?: AttachmentPanelContext }>();

// Key every provider by request ID. Descendants destructure injected refs in setup and would
// keep reading the previous member's refs if this instance were reused for a different member.
providePopupContexts({
  ctx: props.contexts.ctx,
  attachmentPanel: props.attachmentPanel ?? props.contexts.attachmentPanel,
});
</script>

<template>
  <slot />
</template>
