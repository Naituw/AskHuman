<script setup lang="ts">
import "../styles/markdown-link-icons.css";
import { nextTick, onBeforeUnmount, onMounted, ref, watch } from "vue";
import { useI18n } from "vue-i18n";
import { enhanceInlineMermaid } from "../lib/inlineMermaid";
import { enhanceWideBlocks } from "../lib/inlineWideBlocks";
import { attachCodeHighlightUpgrade, codeCopyButtonHtml, decorateAttachmentInlines, handleCodeCopyClick, markdownReady } from "../lib/markdown";
import { hydrateImages, type DocumentImages, type RemoteDocumentImages } from "../lib/markdownImages";
import { wrapTable } from "../lib/markdownHtml";
import { shouldDefaultWrap } from "../lib/wideBlocks";
import { effectiveColorScheme } from "../lib/theme";

const props = defineProps<{ html: string; documentImages?: DocumentImages; remoteDocumentImages?: RemoteDocumentImages; localLinkPath?: (link: Element) => string | null }>();
const root = ref<HTMLElement | null>(null);
const { t, locale } = useI18n();
let generation = 0;
let mounted = false;
let dispose: (() => void) | undefined;

// The attachment renderer supplies sanitized HTML, including its own link destinations.
function wrapAttachmentBlocks(element: HTMLElement) {
  const copy = codeCopyButtonHtml({ copyLabel: t("common.copyCode"), copiedLabel: t("common.copied") });
  for (const code of element.querySelectorAll<HTMLElement>("pre > code")) {
    const diagram = code.closest(".mermaid-block");
    if (diagram) {
      diagram.classList.add("code-block");
      diagram.insertAdjacentHTML("beforeend", copy);
      continue;
    }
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
  element.querySelectorAll("table").forEach(wrapTable);
}

let lastHydratedHtml: string | null = null;
let domMutated = false;

async function hydrate(forceReset = false) {
  const token = ++generation;
  dispose?.();
  await Promise.all([nextTick(), markdownReady]);
  if (!mounted || token !== generation || !root.value) return;
  if (forceReset || (lastHydratedHtml === props.html && domMutated)) {
    root.value.innerHTML = props.html;
  }
  lastHydratedHtml = props.html;
  decorateAttachmentInlines(root.value, props.localLinkPath);
  wrapAttachmentBlocks(root.value);
  const disposeCodeHighlight = attachCodeHighlightUpgrade(root.value);
  const disposeWideBlocks = enhanceWideBlocks(root.value, { t });
  function announceUpdate(heightDelta = 0) {
    root.value?.dispatchEvent(new CustomEvent("markdown-content-updated", { bubbles: true, detail: { heightDelta } }));
  }
  const disposeImages = (props.documentImages || props.remoteDocumentImages) && hydrateImages(root.value, { remoteFile: props.remoteDocumentImages, file: props.documentImages, t, panel: true, changed: announceUpdate });
  const disposeDiagrams = enhanceInlineMermaid(root.value, { t, announceUpdate });
  domMutated = true;
  dispose = () => { disposeCodeHighlight(); disposeImages?.(); disposeWideBlocks(); disposeDiagrams(); };
  announceUpdate();
}
onMounted(() => { mounted = true; void hydrate(false); });
watch([() => props.html, effectiveColorScheme, locale, () => props.documentImages, () => props.remoteDocumentImages], (next, prev) => {
  if (!mounted) return;
  const htmlChanged = next[0] !== prev[0];
  if (!htmlChanged && next[1] !== prev[1] && next[2] === prev[2] && next[3] === prev[3] && next[4] === prev[4] && !props.html.includes("mermaid-block") && !/data-md-(dark|light)=/.test(props.html)) {
    return;
  }
  void hydrate(!htmlChanged);
}, { flush: "post" });
onBeforeUnmount(() => { mounted = false; generation++; dispose?.(); });
</script>

<template><article ref="root" class="markdown-body attachment-preview-markdown" v-html="html" @click="handleCodeCopyClick"></article></template>
