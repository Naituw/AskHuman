<script setup lang="ts">
import "../styles/markdown-link-icons.css";
import { ref, watch } from "vue";
import { useI18n } from "vue-i18n";
import { enhanceWideBlocks } from "../lib/inlineWideBlocks";

const props = defineProps<{ html: string }>();
const root = ref<HTMLElement | null>(null);
const { t, locale } = useI18n();
watch([root, () => props.html, locale], (_, __, onCleanup) => {
  if (root.value) onCleanup(enhanceWideBlocks(root.value, { t }));
}, { flush: "post" });
</script>

<template><div ref="root" class="markdown-body" v-html="html"></div></template>
