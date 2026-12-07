<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, ref, watch } from "vue";
import { useI18n } from "vue-i18n";
import { desktopPlatform } from "../../lib/platform";
import { openPath } from "../../lib/ipc";
import { directoryOf, handleMarkdownLinkClick, localFileTarget, resolveMarkdownLink } from "../../lib/markdownLinks";
import { useAttachmentPanelContext } from "./attachmentPanelContext";
import { useNativeAttachmentPreview } from "./useNativeAttachmentPreview";
import AttachmentDiffPreview from "./AttachmentDiffPreview.vue";
import InlineBlockMermaidPreview from "./InlineBlockMermaidPreview.vue";
import InlineBlockTable from "./InlineBlockTable.vue";
import AttachmentImagePreview from "./AttachmentImagePreview.vue";
import AttachmentMarkdownContent from "../../components/AttachmentMarkdownContent.vue";
import HtmlSandboxFrame from "../../components/HtmlSandboxFrame.vue";
import FindBar from "./FindBar.vue";
import type { FindBarState } from "./useFindSession";
import { useAttachmentFind } from "./useAttachmentFind";

const props = defineProps<{ find?: FindBarState; layoutRevision?: number }>();

const { t } = useI18n();
// The host (Popup or History window) decides which owner the panel reads and whether find is wired.
const { previewFile, previewIndex, previewName, previewCount, previewKey, isReplyPreview, showPreview, stopPreview, openFile, openPreviewFile, primaryBrowser, browserOpening, browserActionError, browserErrorIndex, showPreviewMenu, revealFile,
  popupActive, panelContent: previewContent, panelLoading: previewLoading, panelReadingState: currentReadingState, onAttachmentDragStart, previewActionError, ownerId, remote, nativePreviewBlocked, previewTransition, previewLayout, submitWithBareEnter, registerNativePreviewSync, dispatchNativePreview,
  findSupported, findActive, findScope, openFind, refreshFind, registerAttachmentFind,
  activeBlock, blockMode, isInlineBlockPreview, isLinkedPreview, canGoBack, goBack, activateLink, showLinkMenu } = useAttachmentPanelContext();
const isRemoteAttachment = computed(() => !!remote?.value);
const nativeBody = ref<HTMLElement | null>(null);
const { nativeFailed, syncNativePreview } = useNativeAttachmentPreview({
  requestId: ownerId, index: previewIndex, element: nativeBody, dispatch: dispatchNativePreview,
  active: computed(() => popupActive.value && previewContent.value?.kind === "native"),
  blocked: computed(() => nativePreviewBlocked.value || !!previewTransition.value),
  bareEnter: submitWithBareEnter, revision: computed(() => props.layoutRevision ?? previewLayout.value.revision),
});
registerNativePreviewSync?.(syncNativePreview);
onBeforeUnmount(() => registerNativePreviewSync?.(null));
const body = ref<HTMLElement | null>(null);
const top = ref(0);
const imageFailed = ref(false);
const actionError = ref(false);
const blockModeLabel = computed(() => {
  switch (activeBlock.value?.kind) {
    case "code": return t("common.wideBlock.wrap");
    case "table": return t(blockMode.value ? "common.wideBlock.tableView" : "common.wideBlock.cardView");
    case "mermaid": return t(blockMode.value ? "common.mermaid.showDiagram" : "common.mermaid.showSource");
    case "html": return t(blockMode.value ? "common.htmlPreview.showPreview" : "common.htmlPreview.showSource");
  }
});
const fileActions = computed(() => !isReplyPreview.value && !isInlineBlockPreview.value && !isRemoteAttachment.value);
const blockCopyLabel = ref("");
let copyTimer: ReturnType<typeof setTimeout>;
watch(activeBlock, () => { blockCopyLabel.value = ""; clearTimeout(copyTimer); });
onBeforeUnmount(() => clearTimeout(copyTimer));
async function copyBlock() {
  const block = activeBlock.value!;
  let feedback: string;
  try { await navigator.clipboard.writeText(block.text); feedback = t("common.copied"); }
  catch { feedback = t("common.wideBlock.copyFailed"); }
  if (activeBlock.value !== block) return;
  blockCopyLabel.value = feedback;
  clearTimeout(copyTimer);
  copyTimer = setTimeout(() => { blockCopyLabel.value = ""; }, 1500);
}

const canToggle = computed(
  () =>
    previewContent.value?.kind === "markdown" ||
    previewContent.value?.kind === "diff" ||
    previewContent.value?.kind === "html",
);
const raw = computed(() => !!(canToggle.value && currentReadingState.value?.raw));
const reason = computed(() => nativeFailed.value ? "unsupported" : imageFailed.value ? "imageFailed" : previewContent.value?.kind === "unavailable" ? previewContent.value.reason : null);
let restoreVersion = 0;
function saveScroll(state = currentReadingState.value) {
  if (!body.value || !state) return;
  state.scroll[state.raw ? "raw" : "preview"] = { top: body.value.scrollTop, left: body.value.scrollLeft };
  top.value = body.value.scrollTop;
}
async function restoreScroll() {
  const version = ++restoreVersion;
  await nextTick();
  if (!isInlineBlockPreview.value) await new Promise<void>(resolve => requestAnimationFrame(() => resolve()));
  if (version !== restoreVersion || !body.value || !currentReadingState.value) return;
  const state = currentReadingState.value;
  const saved = state.scroll[state.raw ? "raw" : "preview"];
  body.value.scrollTop = saved.top; body.value.scrollLeft = saved.left; top.value = body.value.scrollTop;
}
function toggleRaw() { saveScroll(); if (currentReadingState.value) currentReadingState.value.raw = !currentReadingState.value.raw; void restoreScroll(); }
const { adapter, diffQuery, diffCaseSensitive, diffCurrent } = useAttachmentFind({
  requestId: ownerId, index: previewIndex, content: previewContent,
  loading: previewLoading, raw: computed(() => isInlineBlockPreview.value ? blockMode.value : raw.value), active: popupActive,
  enabled: computed(() => findActive.value && findScope.value === "attachment"),
  body, nativeBody, failed: reason, restoreScroll, syncNative: syncNativePreview, setTop: value => { top.value = value; },
});
const unregisterAttachmentFind = registerAttachmentFind(adapter);
if (unregisterAttachmentFind) onBeforeUnmount(unregisterAttachmentFind);
// Capture the departing item's viewport before Vue replaces its body.
watch(currentReadingState, (_, previous) => saveScroll(previous));
watch(previewKey, () => { imageFailed.value = false; actionError.value = false; }, { flush: "sync" });
watch([body, previewContent], () => { if (popupActive.value) void restoreScroll(); }, { flush: "post" });
watch(popupActive, value => { if (value) void restoreScroll(); else saveScroll(); }, { flush: "sync" });
onBeforeUnmount(() => { saveScroll(); restoreVersion++; });
async function reveal() { actionError.value = false; try { await revealFile(); } catch { actionError.value = true; } }
function markdownClick(event: MouseEvent) {
  const anchor = (event.target as Element)?.closest("a"); if (!anchor) return;
  event.preventDefault(); const href = anchor.getAttribute("href") ?? "";
  if (activeBlock.value && !anchor.hasAttribute("data-local-file")) {
    handleMarkdownLinkClick(event);
    return;
  }
  if (href.startsWith('#')) {
    let id: string;
    try { id = decodeURIComponent(href.slice(1)); } catch { return; }
    const target = body.value?.querySelector(`[id="${CSS.escape(id)}"]`); target?.scrollIntoView();
  } else if (/^(https?:\/\/|mailto:)/i.test(href)) { void openPath(href).catch(() => {}); }
  else if (!isRemoteAttachment.value) { const path = localLinkPath(anchor); if (path) activateLink(path, event, true); }
}
// A link to a local file in the Markdown file on show carries what the author wrote; a relative one is relative to that file.
function localLinkPath(anchor: Element): string | null {
  if (isRemoteAttachment.value) return null;
  const destination = anchor.getAttribute("data-local-link"), file = previewFile.value;
  if (activeBlock.value) return anchor.getAttribute("data-local-file");
  return destination && file ? localFileTarget(resolveMarkdownLink(destination, directoryOf(file.path))) : null;
}
function markdownContextMenu(event: MouseEvent) {
  if (isRemoteAttachment.value) return;
  const anchor = (event.target as Element)?.closest?.("a[data-local-link], a[data-local-file]");
  const path = anchor ? localLinkPath(anchor) : null;
  if (!path) return;
  event.preventDefault(); showLinkMenu(path);
}
</script>
<template>
  <aside class="attachment-preview" :aria-label="t('popup.preview.title')">
    <!-- Explicit regions preserve the pointer behavior of controls and preview content. -->
    <header class="attachment-preview-toolbar" data-find-skip data-tauri-drag-region>
      <span class="attachment-preview-title" data-tauri-drag-region>
        <button v-if="canGoBack" type="button" class="attachment-preview-back" :title="t('popup.preview.back')" :aria-label="t('popup.preview.back')" @click="goBack()">‹ {{ t('popup.preview.back') }}</button>
        <span class="attachment-preview-name" :title="previewName || t('popup.replyImage')" data-tauri-drag-region>{{ previewName || t('popup.replyImage') }}</span>
        <span v-if="!isInlineBlockPreview" class="attachment-preview-mode-slot" data-tauri-drag-region>
          <button v-if="canToggle" type="button" class="attachment-preview-mode" @click="toggleRaw">{{ t(raw ? 'popup.preview.rendered' : 'popup.preview.raw') }}</button>
        </span>
      </span>
      <div class="attachment-preview-actions" data-tauri-drag-region>
        <!-- A file the text links to is shown on its own: there is nothing to step through. -->
        <template v-if="!isLinkedPreview && !isInlineBlockPreview">
          <span class="attachment-preview-count" data-tauri-drag-region>{{ (previewIndex ?? 0) + 1 }} / {{ previewCount }}</span>
          <button type="button" :disabled="previewIndex === 0" :aria-label="t('popup.prev')" @click="showPreview((previewIndex ?? 0) - 1)">‹</button>
          <button type="button" :disabled="previewIndex === previewCount - 1" :aria-label="t('popup.next')" @click="showPreview((previewIndex ?? 0) + 1)">›</button>
        </template>
        <button v-if="findSupported && !isReplyPreview && ((activeBlock?.kind !== 'mermaid' && activeBlock?.kind !== 'html') || blockMode) && (previewContent?.kind !== 'html' || raw)" type="button" class="attachment-preview-find" :title="t('popup.find.attachmentShortcut')" :aria-label="t('popup.find.attachmentShortcut')" @click="openFind(true, 'attachment')">
          <svg viewBox="0 0 24 24" width="14" height="14" fill="none" stroke="currentColor" stroke-width="2" aria-hidden="true"><circle cx="10" cy="10" r="7"/><path d="m15 15 6 6"/></svg>
        </button>
        <template v-if="activeBlock">
          <button v-if="activeBlock.kind !== 'table' || activeBlock.rows !== 0" type="button" class="block-mode" :aria-pressed="blockMode" @click="blockMode = !blockMode">{{ blockModeLabel }}</button>
          <button type="button" class="block-copy" @click="copyBlock">{{ blockCopyLabel || t('common.wideBlock.copy') }}</button>
        </template>
        <button v-if="fileActions" type="button" class="attachment-preview-open" :disabled="previewLoading || (primaryBrowser && browserOpening)" :aria-busy="primaryBrowser && browserOpening" @click="openPreviewFile()">{{ t(primaryBrowser ? 'popup.preview.openBrowser' : 'popup.preview.open') }}</button>
        <button v-if="fileActions" type="button" :aria-label="t('popup.preview.more')" @click="showPreviewMenu()">⋯</button>
        <button type="button" :aria-label="t('popup.preview.close')" @click="stopPreview()">×</button>
      </div>
    </header>
    <FindBar v-if="find && findActive && findScope === 'attachment'" :find="find" :preview-open="true"
      :open-original="!isRemoteAttachment && previewFile ? () => openFile(previewFile!) : undefined" />
    <p v-if="fileActions && previewActionError" class="attachment-preview-notice" role="alert">{{ t('popup.preview.actionFailed') }}</p>
    <p v-if="fileActions && browserActionError && browserErrorIndex === previewIndex" class="attachment-preview-notice" role="alert">{{ t(`popup.preview.${browserActionError}`) }} <button type="button" @click="previewFile && openFile(previewFile)">{{ t('popup.preview.openOriginal') }}</button></p>
    <template v-if="activeBlock">
      <InlineBlockMermaidPreview v-if="activeBlock.kind === 'mermaid' && currentReadingState" :view="currentReadingState.image" v-show="!blockMode" :key="`diagram-${activeBlock.id}`" :source="activeBlock.text" @failed="blockMode = true" />
      <HtmlSandboxFrame v-else-if="activeBlock.kind === 'html' && !blockMode" :key="`html-${activeBlock.id}`" :source="activeBlock.text" mode="panel" :title="activeBlock.title" />
      <div v-if="(activeBlock.kind !== 'mermaid' && activeBlock.kind !== 'html') || blockMode" :key="activeBlock.id" ref="body" class="attachment-preview-body" tabindex="0" @scroll.passive="saveScroll()">
        <InlineBlockTable v-if="activeBlock.kind === 'table'" :html="activeBlock.html" :card="blockMode"
          @click="markdownClick" @contextmenu="markdownContextMenu" />
        <pre v-else class="attachment-preview-text inline-block-code" :class="{ 'is-wrapped': activeBlock.kind === 'code' && blockMode }">{{ activeBlock.text }}</pre>
      </div>
    </template>
    <div v-else-if="previewLoading" class="attachment-preview-status" role="status" data-tauri-drag-region>{{ t('common.loading') }}</div>
    <div v-else-if="reason" class="attachment-preview-status" role="status" data-tauri-drag-region>
      <strong>{{ previewName || t('popup.replyImage') }}</strong><p>{{ t(`popup.preview.${reason}`) }}</p>
      <div v-if="!isReplyPreview && !isRemoteAttachment" class="attachment-preview-file-actions" data-tauri-drag-region>
        <button type="button" @click="previewFile && openFile(previewFile)">{{ t('popup.preview.open') }}</button>
        <button type="button" @click="reveal()">{{ t(`popup.preview.reveal.${desktopPlatform}`) }}</button>
      </div>
      <p v-if="actionError" role="alert">{{ t('popup.preview.actionFailed') }}</p>
    </div>
    <AttachmentImagePreview v-else-if="previewContent?.kind === 'image' && currentReadingState" :key="previewKey"
      v-bind="previewContent" :name="previewName || t('popup.replyImage')" :state="currentReadingState.image" :draggable="!isReplyPreview && !isRemoteAttachment"
      @drag="!isRemoteAttachment && previewFile && onAttachmentDragStart(previewFile, $event)" @error="imageFailed = true" />
    <template v-else-if="previewContent?.kind === 'native'">
      <p v-if="previewContent.imageCount" class="attachment-preview-notice">{{ t('popup.preview.multipleImages', { n: previewContent.imageCount }) }}</p>
      <div ref="nativeBody" class="attachment-preview-body attachment-preview-native" :aria-label="t('popup.preview.system')"></div>
    </template>
    <HtmlSandboxFrame v-else-if="previewContent?.kind === 'html' && !raw" :key="`html-file-${previewKey}`" :source="previewContent.text" mode="panel" :title="previewName || t('common.htmlPreview.title')" />
    <div v-else ref="body" class="attachment-preview-body" tabindex="0" @scroll.passive="saveScroll()" @markdown-content-updated="refreshFind">
      <pre v-if="previewContent && (raw || previewContent.kind === 'text')" class="attachment-preview-text">{{ 'text' in previewContent ? previewContent.text : '' }}</pre>
      <AttachmentMarkdownContent v-else-if="previewContent?.kind === 'markdown'" :key="previewIndex ?? 0" class="attachment-preview-markdown" @click="markdownClick" @contextmenu="markdownContextMenu" :html="previewContent.html" />
      <template v-else-if="previewContent?.kind === 'diff'">
        <p v-if="previewContent.parsed.notice" class="attachment-preview-notice">{{ t('popup.preview.diffPlain') }}</p>
        <AttachmentDiffPreview :parsed="previewContent.parsed" :viewport="body" :top="top" :query="diffQuery" :case-sensitive="diffCaseSensitive" :current="diffCurrent" />
      </template>
    </div>
  </aside>
</template>
