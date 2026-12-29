<script setup lang="ts">
import { shallowRef, watch } from "vue";
import { useI18n } from "vue-i18n";
import type { MermaidDocument } from "../../lib/mermaid";
import { loadMermaidAdapter } from "../../lib/mermaidLoader";
import { effectiveColorScheme } from "../../lib/theme";
import AttachmentZoomPreview from "./AttachmentZoomPreview.vue";
import type { ReadingState } from "./useAttachmentContent";

const props = defineProps<{ source: string; view: ReadingState["image"] }>();
const emit = defineEmits<{ failed: [] }>();
const { t } = useI18n();
const diagram = shallowRef<MermaidDocument | null>(null);
const status = shallowRef("rendering");
watch([() => props.source, effectiveColorScheme], async ([source, scheme], _, onCleanup) => {
  let current = true;
  onCleanup(() => { current = false; });
  diagram.value = null;
  status.value = "rendering";
  try {
    const renderer = await loadMermaidAdapter();
    if (!current) return;
    const result = await renderer.renderMermaid(source, scheme, 14);
    if (current) diagram.value = result;
  } catch {
    if (current) { status.value = "failed"; emit("failed"); }
  }
}, { immediate: true });
</script>
<template>
  <AttachmentZoomPreview v-if="diagram" class="inline-block-mermaid" :width="diagram.width" :height="diagram.height"
    :state="view" fit-width v-slot="{ scale }">
    <iframe class="mermaid-frame" sandbox="" referrerpolicy="no-referrer" scrolling="no" tabindex="-1"
      :title="diagram.accTitle || diagram.accDescription || t('common.mermaid.diagram')" :src="diagram.documentUrl"
      :style="{ width: diagram.width + 'px', height: diagram.height + 'px', transform: 'scale(' + scale + ')' }" />
  </AttachmentZoomPreview>
  <div v-else class="attachment-preview-status" role="status">{{ t(`common.mermaid.${status}`) }}</div>
</template>
