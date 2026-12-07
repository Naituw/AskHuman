<script setup lang="ts">
import { nextTick, onBeforeUnmount, onMounted, ref, watch } from "vue";
import { useI18n } from "vue-i18n";
import { enhanceAttachmentMermaid } from "../lib/attachmentMermaid";
import { enhanceWideBlocks } from "../lib/inlineWideBlocks";
import { codeCopyButtonHtml, handleCodeCopyClick } from "../lib/markdown";
import { shouldDefaultWrap } from "../lib/wideBlocks";
import { effectiveColorScheme } from "../lib/theme";

const props = defineProps<{ html: string }>();
const root = ref<HTMLElement | null>(null);
const { t, locale } = useI18n();
let generation = 0;
let mounted = false;
let dispose: (() => void) | undefined;

// The attachment renderer supplies sanitized HTML, including its own link destinations.
function wrapAttachmentBlocks(element: HTMLElement) {
  const copy = codeCopyButtonHtml({ copyLabel: t("common.copyCode"), copiedLabel: t("common.copied") });
  for (const code of element.querySelectorAll<HTMLElement>("pre > code")) {
    if (code.closest(".mermaid-block")) continue;
    const pre = code.parentElement!;
    const block = document.createElement("div");
    block.className = "code-block";
    const language = Array.from(code.classList).find(name => name.startsWith("language-"))?.slice(9);
    if (language) block.dataset.lang = language;
    block.dataset.defaultWrap = String(shouldDefaultWrap(language, code.textContent!));
    pre.replaceWith(block);
    block.append(pre);
    block.insertAdjacentHTML("beforeend", copy);
  }
  for (const table of element.querySelectorAll("table")) {
    const headers = Array.from(table.tHead!.rows[0].cells, th => th.textContent!);
    const block = document.createElement("div");
    block.className = "table-block";
    block.dataset.cols = String(headers.length);
    block.dataset.rows = String(table.rows.length - 1);
    for (const td of table.querySelectorAll<HTMLTableCellElement>("tbody td")) {
      td.dataset.colLabel = headers[td.cellIndex];
    }
    const scroll = document.createElement("div");
    scroll.className = "table-scroll";
    table.replaceWith(block);
    block.append(scroll);
    scroll.append(table);
  }
}

let lastHydratedHtml: string | null = null;
let domMutated = false;

async function hydrate(forceReset = false) {
  const token = ++generation;
  dispose?.();
  await nextTick();
  if (!mounted || token !== generation || !root.value) return;
  if (forceReset || (lastHydratedHtml === props.html && domMutated)) {
    root.value.innerHTML = props.html;
  }
  lastHydratedHtml = props.html;
  wrapAttachmentBlocks(root.value);
  const disposeWideBlocks = enhanceWideBlocks(root.value, { t });
  const diagrams = enhanceAttachmentMermaid(root.value, {
    theme: effectiveColorScheme.value,
    labels: {
      copy: t("common.copyCode"), copied: t("common.copied"),
      diagram: t("common.mermaid.diagram"), showSource: t("common.mermaid.showSource"),
      showDiagram: t("common.mermaid.showDiagram"), rendering: t("common.mermaid.rendering"),
      failed: t("common.mermaid.failed"), tooLarge: t("common.mermaid.tooLarge"), tooMany: t("common.mermaid.tooMany"),
    },
  });
  domMutated = true;
  dispose = () => { disposeWideBlocks(); diagrams.dispose(); };
  root.value.dispatchEvent(new CustomEvent("markdown-content-updated", { bubbles: true }));
}
onMounted(() => { mounted = true; void hydrate(false); });
watch([() => props.html, effectiveColorScheme, locale], (next, prev) => {
  if (!mounted) return;
  const htmlChanged = next[0] !== prev[0];
  if (!htmlChanged && next[1] !== prev[1] && next[2] === prev[2] && !props.html.includes("mermaid-block")) {
    return;
  }
  void hydrate(!htmlChanged);
}, { flush: "post" });
onBeforeUnmount(() => { mounted = false; generation++; dispose?.(); });
</script>

<template><article ref="root" class="markdown-body" v-html="html" @click="handleCodeCopyClick"></article></template>
