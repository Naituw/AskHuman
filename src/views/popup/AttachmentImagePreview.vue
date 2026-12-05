<script setup lang="ts">
import AttachmentZoomPreview from "./AttachmentZoomPreview.vue";
import type { ReadingState } from "./useAttachmentContent";

withDefaults(defineProps<{ url: string; width: number; height: number; name: string; state: ReadingState['image']; draggable?: boolean }>(), { draggable: true });
const emit = defineEmits<{ drag: [event: DragEvent]; error: [] }>();
</script>
<template>
  <AttachmentZoomPreview :width="width" :height="height" :state="state" v-slot="{ canDrag, measure }">
    <img :src="url" :alt="name" :draggable="draggable && canDrag"
      @dragstart="draggable && canDrag ? emit('drag', $event) : $event.preventDefault()" @load="measure(true)" @error="emit('error')" />
  </AttachmentZoomPreview>
</template>
