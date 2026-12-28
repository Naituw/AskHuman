<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, ref, watch } from "vue";
import { useI18n } from "vue-i18n";
import { useWorkspace } from "./inboxWorkspace";
import { desktopPlatform, primaryModifierPressed } from "../../lib/platform";
import { openPath } from "../../lib/ipc";
import { directoryOf, handleMarkdownLinkClick, localFileTarget, resolveMarkdownLink } from "../../lib/markdownLinks";
import { attachCodeHighlightUpgrade, highlightCodeHtml, isEligibleHighlightLanguage } from "../../lib/markdown";
import * as annotationsEngine from "../../lib/annotations";
import {
  extractDiffSelectionLocation,
  findNearestHeading,
  MAX_ATTACHMENT_NOTE_CHARS,
  targetKey,
} from "../../lib/attachmentAnnotations";
import type { AttachmentAnnotationTarget, DiffSide, TextAnnotationViewMode } from "../../lib/types";
import type { HtmlFindHandle, HtmlFindKey } from "../../lib/htmlFind";
import { useAttachmentPanelContext } from "./attachmentPanelContext";
import { useNativeAttachmentPreview } from "./useNativeAttachmentPreview";
import AttachmentDiffPreview from "./AttachmentDiffPreview.vue";
import AttachmentSourcePreview, { type SourceFindHandle } from "./AttachmentSourcePreview.vue";
import InlineBlockMermaidPreview from "./InlineBlockMermaidPreview.vue";
import InlineBlockTable from "./InlineBlockTable.vue";
import AttachmentImagePreview from "./AttachmentImagePreview.vue";
import type { RemoteDocumentImages } from "../../lib/markdownImages";
import AttachmentMarkdownContent from "../../components/AttachmentMarkdownContent.vue";
import TodoRefPanel from "./TodoRefPanel.vue";
import HtmlAnnotationSurface from "../../components/HtmlAnnotationSurface.vue";
import FindBar from "./FindBar.vue";
import InboxRowMenu from "./InboxRowMenu.vue";
import type { FindBarState } from "./useFindSession";
import { useAttachmentFind } from "./useAttachmentFind";

// `moving` is set while a drawer slides in or out: a native view would not follow it.
const props = defineProps<{ find?: FindBarState; layoutRevision?: number; moving?: boolean }>();

const { t } = useI18n();
const persistent = useWorkspace();
// The host (Popup or History window) decides which owner the panel reads and whether find is wired.
const { previewFile, previewIndex, previewName, previewCount, previewKey, isReplyPreview, replyPreviewQuestion, selectedReplyImage, showPreview, stopPreview, openFile, openPreviewFile, primaryBrowser, browserOpening, browserActionError, browserErrorIndex, showPreviewMenu, revealFile,
  remoteReadyPaths, remoteSaved, remoteSavedBannerIndex, remoteDownloading, remoteDownloadError, downloadRemoteAttachment, saveRemoteAttachmentAs, revealRemoteSaved, dismissRemoteSavedNotice,
  ownerProject, popupActive, panelContent: previewContent, panelLoading: previewLoading, panelReadingState: currentReadingState, onAttachmentDragStart, previewActionError, ownerId, previewOriginLabel, remote, previewList, attachmentVisualOrder, nativePreviewBlocked, previewTransition, previewLayout, submitWithBareEnter, registerNativePreviewSync, dispatchNativePreview,
  findSupported, findActive, findScope, openFind, refreshFind, registerAttachmentFind,
  activeBlock, blockMode, isInlineBlockPreview, activeTodoId, isLinkedPreview, canGoBack, goBack, activateLink, showLinkMenu,
  remoteReadOnly, visitRemoteDocumentImage, remoteCachedImageUrls,
  attachmentAnnotations, replyPreviewFileActions } = useAttachmentPanelContext();
const isRemoteAttachment = computed(() => !!remote?.value || !!remoteReadOnly?.value);
const remoteActions = computed(() => !isReplyPreview.value && !isInlineBlockPreview.value && isRemoteAttachment.value);
const remoteUnavailableReason = computed(() => reason.value === "tooLarge" || reason.value === "missing");
const currentRemoteReady = computed(() => {
  const idx = previewIndex.value;
  return idx !== null && Boolean(remoteReadyPaths.value[idx]);
});
const currentRemoteSavedNotice = computed(() => {
  const idx = previewIndex.value;
  if (!remoteActions.value || idx === null || remoteSavedBannerIndex.value !== idx) return null;
  return remoteSaved.value[idx] ?? null;
});
const nativeBody = ref<HTMLElement | null>(null);
// The panel's own element: as a drawer's card it is rounded, and rounds the corner a native view shares with it.
const panel = ref<HTMLElement | null>(null);
// The menu the file name in the header opens, listing the attachments. It floats over the preview, so a native view steps aside for it.
const picker = ref<{ anchor: HTMLElement; x: number; y: number } | null>(null);
const { nativeFailed, syncNativePreview } = useNativeAttachmentPreview({
  requestId: ownerId, index: previewIndex, element: nativeBody, corner: panel, dispatch: dispatchNativePreview,
  active: computed(() => popupActive.value && previewContent.value?.kind === "native"),
  blocked: computed(() => nativePreviewBlocked.value || !!previewTransition.value || !!picker.value || !!props.moving),
  bareEnter: submitWithBareEnter, revision: computed(() => props.layoutRevision ?? previewLayout.value.revision),
});
registerNativePreviewSync?.(syncNativePreview);
onBeforeUnmount(() => registerNativePreviewSync?.(null));
const body = ref<HTMLElement | null>(null);
const htmlSurfaceRef = ref<InstanceType<typeof HtmlAnnotationSurface> | null>(null);
const sourcePreviewRef = ref<SourceFindHandle | null>(null);
watch([htmlSurfaceRef, activeBlock], ([surface, block]) => {
  if (!surface || !block?.htmlSelection) return;
  surface.openSelection(block.htmlSelection);
  delete block.htmlSelection;
}, { flush: "post" });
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
// Keep wrap toggling (`blockMode` on `kind === "code"`) out of this computed so toggling wrap
// does not replace `v-html` and clear active in-panel Find marks.
const expandedCodeLanguage = computed(() => {
  const block = activeBlock.value;
  if (!block) return null;
  if (block.kind === "code") return block.language && isEligibleHighlightLanguage(block.language) ? block.language : null;
  if (block.kind === "html" && blockMode.value) return "html";
  return null;
});
const expandedCodeHtml = computed(() => {
  const block = activeBlock.value;
  const language = expandedCodeLanguage.value;
  if (!block || !language) return null;
  return highlightCodeHtml(block.text, language);
});
let disposeExpandedHighlight: (() => void) | null = null;
watch(
  [body, activeBlock, expandedCodeLanguage, expandedCodeHtml],
  ([container, _block, language, html]) => {
    disposeExpandedHighlight?.();
    disposeExpandedHighlight = null;
    if (!container || !language || html !== null) return;
    disposeExpandedHighlight = attachCodeHighlightUpgrade(container, (el) => {
      const code = el.querySelector<HTMLElement>(".inline-block-code > code");
      return code && code.dataset.ahHighlighted !== "1" && !code.querySelector(".ah-hl")
        ? [{ code, language }]
        : [];
    });
  },
  { flush: "post", immediate: true },
);
onBeforeUnmount(() => {
  disposeExpandedHighlight?.();
  disposeExpandedHighlight = null;
});
const hasReplyFileActions = computed(() => isReplyPreview.value && Boolean(replyPreviewFileActions?.available.value));
const fileActions = computed(() => (!isReplyPreview.value || hasReplyFileActions.value) && !isInlineBlockPreview.value && !isRemoteAttachment.value);
// With more than one attachment the file name in the header is where another one is picked: a drawer's scrim hides the answer's own
// list, and the arrows only step. A file the text links to, a reply image and a block stand alone.
const previewOrder = computed(() => !isReplyPreview.value && attachmentVisualOrder
  ? attachmentVisualOrder.value
  : Array.from({ length: previewCount.value }, (_, index) => index));
const previewPosition = computed(() => previewOrder.value.indexOf(previewIndex.value ?? 0));
const pickerEntries = computed(() => {
  const list = previewList?.value;
  return list ? previewOrder.value.map(index => ({ index, file: list[index] })) : [];
});
const pickable = computed(() => persistent.value && !isLinkedPreview.value && !isInlineBlockPreview.value && !isReplyPreview.value && (previewList?.value.length ?? 0) > 1);
function togglePicker(event: Event, open?: boolean) {
  const anchor = event.currentTarget as HTMLElement;
  const { left, bottom } = anchor.getBoundingClientRect();
  picker.value = (open ?? !picker.value) ? { anchor, x: left, y: bottom + 4 } : null;
}
function pick(index: number) {
  const anchor = picker.value?.anchor;
  picker.value = null;
  showPreview(index);
  anchor?.focus({ preventScroll: true });
}
watch(pickable, shown => { if (!shown) picker.value = null; });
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
const sourceContent = computed(() => {
  const content = previewContent.value;
  if (!content || isInlineBlockPreview.value) return null;
  if (content.kind === "text") return content;
  return raw.value && (content.kind === "markdown" || content.kind === "html" || content.kind === "diff") ? content : null;
});
const reason = computed(() => nativeFailed.value ? "unsupported" : imageFailed.value ? "imageFailed" : previewContent.value?.kind === "unavailable" ? previewContent.value.reason : null);
// A todo beside the message has no text for the attachment find to search: it answers "unsupported" instead of waiting.
const findFailed = computed(() => activeTodoId.value !== null ? "unsupported" : reason.value);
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
  if (sourcePreviewRef.value) {
    await sourcePreviewRef.value.syncScroll(saved.top, saved.left);
    if (version !== restoreVersion || !body.value) return;
  } else {
    body.value.scrollTop = saved.top;
    body.value.scrollLeft = saved.left;
  }
  top.value = body.value.scrollTop;
}
function toggleRaw() { saveScroll(); if (currentReadingState.value) currentReadingState.value.raw = !currentReadingState.value.raw; void restoreScroll(); }
const { adapter, diffQuery, diffCaseSensitive, diffCurrent } = useAttachmentFind({
  requestId: ownerId, index: previewIndex, content: previewContent,
  loading: previewLoading, raw: computed(() => isInlineBlockPreview.value ? blockMode.value : raw.value), active: popupActive,
  enabled: computed(() => findActive.value && findScope.value === "attachment"),
  body, nativeBody, failed: findFailed, restoreScroll, syncNative: syncNativePreview, setTop: value => { top.value = value; },
  html: computed<HtmlFindHandle | null>(() => htmlSurfaceRef.value),
  source: computed(() => sourcePreviewRef.value),
});
const unregisterAttachmentFind = registerAttachmentFind(adapter);
if (unregisterAttachmentFind) onBeforeUnmount(unregisterAttachmentFind);
// Keystrokes inside the sandboxed preview never reach this window; its find shortcuts arrive as messages and run
// the same actions as typed here (the window's own handler is not involved, so its dialog gating is repeated).
function onHtmlFindKey(key: HtmlFindKey) {
  if (!findSupported || nativePreviewBlocked.value) return;
  if (key.key !== "Escape" && (!primaryModifierPressed(key) || key.altKey)) return;
  if (key.key === "f") {
    if (!key.shiftKey) openFind(true, "attachment");
    return;
  }
  if (!props.find || !findActive.value || findScope.value !== "attachment") return;
  if (key.key === "g") void props.find.goFind(key.shiftKey ? -1 : 1);
  else props.find.closeFind();
}
// Capture the departing item's viewport before Vue replaces its body.
watch(currentReadingState, (_, previous) => saveScroll(previous));
watch(previewKey, () => {
  imageFailed.value = false;
  actionError.value = false;
  if (attachmentAnnotations) {
    attachmentAnnotations.activeTool.value = "browse";
    attachmentAnnotations.activeHtmlTool.value = "browse";
    attachmentAnnotations.activeMarkId.value = null;
    attachmentAnnotations.activeHtmlEntryId.value = null;
  }
  docSelection.value = null;
  docEditor.value = null;
}, { flush: "sync" });
watch(previewContent, () => {
  imageFailed.value = false;
}, { flush: "sync" });
watch([body, previewContent], () => { if (popupActive.value) void restoreScroll(); }, { flush: "post" });
watch(popupActive, value => { if (value) void restoreScroll(); else saveScroll(); }, { flush: "sync" });
onBeforeUnmount(() => { saveScroll(); restoreVersion++; });
async function reveal() {
  actionError.value = false;
  try {
    if (hasReplyFileActions.value) await replyPreviewFileActions!.reveal();
    else await revealFile();
  } catch { actionError.value = true; }
}

// ===== Attachment & image annotations (docs/specs/attachment-annotations.md) =====
const currentTarget = computed<AttachmentAnnotationTarget | null>(() => {
  if (activeBlock.value) {
    if (activeBlock.value.kind === "html") {
      return {
        kind: "inlineHtml",
        blockIndex: activeBlock.value.blockIndex ?? 0,
        label: activeBlock.value.title || undefined,
      };
    }
    return null;
  }
  if (isReplyPreview.value) {
    const qIndex = replyPreviewQuestion?.value ?? null;
    const imgIndex = selectedReplyImage?.value ?? null;
    if (qIndex === null || imgIndex === null) return null;
    return {
      kind: "replyImage",
      questionIndex: qIndex,
      imageIndex: imgIndex,
      filename: previewName.value || undefined,
    };
  }
  const file = previewFile.value;
  if (!file) return null;
  if (isLinkedPreview.value) {
    return { kind: "linkedFile", path: file.path, name: file.name };
  }
  return {
    kind: "attachment",
    index: previewIndex.value ?? undefined,
    path: file.path,
    name: file.name,
  };
});
const currentTargetKey = computed(() => (currentTarget.value ? targetKey(currentTarget.value) : null));
const canAnnotateAttachment = computed(
  () => !!attachmentAnnotations && !attachmentAnnotations.readonly && attachmentAnnotations.enabled.value && !!currentTarget.value,
);
const currentImageMarks = computed(() =>
  attachmentAnnotations && currentTarget.value ? attachmentAnnotations.marksForTarget(currentTarget.value) : [],
);
const currentHtmlEntries = computed(() =>
  attachmentAnnotations && currentTarget.value ? attachmentAnnotations.htmlEntriesForTarget(currentTarget.value) : [],
);
const isRenderedHtmlActive = computed(
  () =>
    (activeBlock.value?.kind === "html" && !blockMode.value) ||
    (!activeBlock.value && previewContent.value?.kind === "html" && !raw.value),
);
const canUndoCurrentImage = computed(() =>
  attachmentAnnotations && currentTarget.value ? attachmentAnnotations.canUndoForTarget(currentTarget.value) : false,
);
const canAddCurrentTarget = computed(() =>
  attachmentAnnotations && currentTargetKey.value ? attachmentAnnotations.canAddForKey(currentTargetKey.value) : false,
);
const currentDocViewMode = computed<TextAnnotationViewMode>(() => {
  if (raw.value || previewContent.value?.kind === "text") return "raw";
  return "rendered";
});
const currentDocNotes = computed(() => {
  if (!attachmentAnnotations || !currentTargetKey.value) return [];
  return attachmentAnnotations.textNotesFor(currentTargetKey.value, currentDocViewMode.value);
});
const diffAnnotatedLines = computed<ReadonlySet<number>>(() => {
  const set = new Set<number>();
  if (previewContent.value?.kind !== "diff" || raw.value) return set;
  for (const n of currentDocNotes.value) {
    if (n.lineStart && n.lineStart > 0) {
      const end = n.lineEnd && n.lineEnd >= n.lineStart ? n.lineEnd : n.lineStart;
      for (let line = n.lineStart; line <= end; line++) set.add(line);
    }
  }
  return set;
});

interface PendingDocSelection {
  quote: string;
  start: number;
  end: number;
  lineStart?: number;
  lineEnd?: number;
  heading?: string;
  diffSide?: DiffSide;
  overlapId: number | null;
  x: number;
  y: number;
  anchorLeft: number;
  anchorTop: number;
  anchorBottom: number;
}
interface DocEditorState {
  id: number | null;
  quote: string;
  draft: string;
  start: number;
  end: number;
  lineStart?: number;
  lineEnd?: number;
  heading?: string;
  diffSide?: DiffSide;
  anchorLeft: number;
  anchorTop: number;
  anchorBottom: number;
}

const docSelection = ref<PendingDocSelection | null>(null);
const docEditor = ref<DocEditorState | null>(null);
const docReadonlyNote = ref<{ number: number; quote: string; note: string; top: number } | null>(null);
const docEditorCard = ref<HTMLElement | null>(null);
const docEditorInput = ref<HTMLTextAreaElement | null>(null);
const docEditorPos = ref<{ x: number; y: number } | null>(null);

function docHighlightRoot(): HTMLElement | null {
  if (sourcePreviewRef.value || previewContent.value?.kind !== "markdown" || raw.value) return null;
  return body.value?.querySelector<HTMLElement>(".attachment-preview-markdown") ?? null;
}

function reapplyDocHighlights() {
  const root = docHighlightRoot();
  const notes = currentDocNotes.value;
  if (notes.length > 0) {
    const relocated = sourcePreviewRef.value?.relocatedNotes() ?? (root ? annotationsEngine.relocate(root, notes) : []);
    for (const found of relocated) {
      const hit = notes.find((n) => n.id === found.id);
      if (hit) {
        hit.start = found.start;
        hit.end = found.end;
        hit.anchored = found.located;
      }
    }
  }
  if (!root) return;
  const ed = docEditor.value;
  if (
    notes.length === 0 &&
    !ed &&
    !root.querySelector(`mark[${annotationsEngine.ID_ATTR}], mark[${annotationsEngine.DRAFT_ATTR}]`)
  ) {
    return;
  }
  annotationsEngine.highlight(
    root,
    notes.flatMap((n, i) => (n.anchored ? [{ id: n.id, start: n.start, end: n.end, n: i + 1 }] : [])),
  );
  if (ed && ed.id === null && ed.end > ed.start) {
    annotationsEngine.markDraft(root, { start: ed.start, end: ed.end, quote: ed.quote });
  } else {
    annotationsEngine.markDraft(root, null);
  }
}

function docPassageAnchor(ed: DocEditorState): { left: number; top: number; bottom: number } {
  const sourceRect = sourcePreviewRef.value?.noteAnchorRect(ed.id);
  if (sourceRect) return sourceRect;
  const host = body.value;
  if (!host) return { left: ed.anchorLeft, top: ed.anchorTop, bottom: ed.anchorBottom };
  const hostRect = host.getBoundingClientRect();
  const root = docHighlightRoot();
  if (root) {
    const marks = ed.id === null ? annotationsEngine.draftMarks(root) : annotationsEngine.marksOf(root, ed.id);
    const rects = marks.flatMap((m) => Array.from(m.getClientRects())).filter((r) => r.width > 0 || r.height > 0);
    if (rects.length > 0) {
      const first = rects[0];
      const last = rects[rects.length - 1];
      return {
        left: first.left - hostRect.left + host.scrollLeft,
        top: first.top - hostRect.top + host.scrollTop,
        bottom: last.bottom - hostRect.top + host.scrollTop,
      };
    }
  }
  if (previewContent.value?.kind === "diff" && !raw.value && ed.lineStart) {
    const row = host.querySelector<HTMLElement>(
      `.attachment-diff-line[data-new-line="${ed.lineStart}"], .attachment-diff-line[data-old-line="${ed.lineStart}"]`,
    );
    if (row) {
      const r = row.getBoundingClientRect();
      return {
        left: Math.max(12, r.left - hostRect.left + host.scrollLeft + 48),
        top: r.top - hostRect.top + host.scrollTop,
        bottom: r.bottom - hostRect.top + host.scrollTop,
      };
    }
  }
  return { left: ed.anchorLeft, top: ed.anchorTop, bottom: ed.anchorBottom };
}

function placeDocEditor() {
  const ed = docEditor.value;
  const host = body.value;
  if (!ed || !host) {
    docEditorPos.value = null;
    return;
  }
  const margin = 12;
  const gap = 8;
  const cardW = docEditorCard.value?.offsetWidth || Math.min(320, Math.max(200, host.clientWidth - margin * 2));
  const cardH = docEditorCard.value?.offsetHeight || 164;
  const anchor = docPassageAnchor(ed);
  const viewTop = host.scrollTop;
  const viewBottom = host.scrollTop + host.clientHeight;
  const minX = host.scrollLeft + margin;
  const maxX = Math.max(minX, host.scrollLeft + host.clientWidth - cardW - margin);
  const x = Math.max(minX, Math.min(maxX, anchor.left));
  // Place directly below the selected text; flip directly above when near the bottom of the visible viewport.
  let y = anchor.bottom + gap;
  if (host.clientHeight > 0 && y + cardH > viewBottom - 8 && anchor.top - gap - cardH >= viewTop + 8) {
    y = anchor.top - gap - cardH;
  }
  y = Math.max(8, y);
  docEditorPos.value = { x, y };
}

watch(
  docEditor,
  () => {
    docEditorPos.value = null;
    void nextTick(() => {
      reapplyDocHighlights();
      placeDocEditor();
    });
  },
  { flush: "post" },
);

watch(
  [currentDocNotes, previewContent, raw, previewLoading, sourcePreviewRef],
  () => {
    void nextTick(() => reapplyDocHighlights());
  },
  { flush: "post" },
);

function onBodyContentUpdated() {
  refreshFind();
  reapplyDocHighlights();
}

function refreshDocSelection() {
  if (!canAnnotateAttachment.value || docEditor.value || !body.value) {
    docSelection.value = null;
    return;
  }
  const sel = window.getSelection();
  if (!sel || sel.rangeCount === 0 || sel.isCollapsed) {
    docSelection.value = null;
    return;
  }
  const range = sel.getRangeAt(0);
  if (!body.value.contains(range.commonAncestorContainer)) {
    docSelection.value = null;
    return;
  }
  const bodyRect = body.value.getBoundingClientRect();
  const clientRects = Array.from(range.getClientRects()).filter((r) => r.width > 0 || r.height > 0);
  const rect = range.getBoundingClientRect();
  const firstRect = clientRects[0] ?? rect;
  const lastRect = clientRects[clientRects.length - 1] ?? rect;
  const fabW = 112;
  const fabH = 26;
  const gap = 8;
  const minX = body.value.scrollLeft + 12;
  const maxX = Math.max(minX, body.value.scrollLeft + bodyRect.width - fabW - 12);
  const x = Math.max(minX, Math.min(maxX, rect.left + rect.width / 2 - fabW / 2 - bodyRect.left + body.value.scrollLeft));
  const anchorLeft = firstRect.left - bodyRect.left + body.value.scrollLeft;
  const anchorTop = firstRect.top - bodyRect.top + body.value.scrollTop;
  const anchorBottom = lastRect.bottom - bodyRect.top + body.value.scrollTop;
  const above = anchorTop - fabH - gap;
  const y = above >= body.value.scrollTop + 4 ? above : anchorBottom + gap;

  if (previewContent.value?.kind === "diff" && !raw.value) {
    const quote = sel.toString().replace(/\s+/g, " ").trim();
    if (!quote) {
      docSelection.value = null;
      return;
    }
    const loc = extractDiffSelectionLocation(body.value, range);
    docSelection.value = {
      quote,
      start: 0,
      end: 0,
      lineStart: loc.lineStart,
      lineEnd: loc.lineEnd,
      diffSide: loc.diffSide,
      overlapId: null,
      x,
      y,
      anchorLeft,
      anchorTop,
      anchorBottom,
    };
    return;
  }

  if (sourcePreviewRef.value) {
    const anchor = sourcePreviewRef.value.currentSelectionAnchor();
    docSelection.value = anchor ? { ...anchor, x, y, anchorLeft, anchorTop, anchorBottom } : null;
    return;
  }
  const root = docHighlightRoot();
  const anchor = root && annotationsEngine.currentAnchor(root);
  if (!anchor) {
    docSelection.value = null;
    return;
  }
  const overlapId = annotationsEngine.overlapping(
    currentDocNotes.value.filter((n) => n.anchored),
    anchor,
  );
  docSelection.value = {
    ...anchor,
    heading: findNearestHeading(root, range),
    overlapId,
    x,
    y,
    anchorLeft,
    anchorTop,
    anchorBottom,
  };
}

function startDocAnnotationFromSelection() {
  const sel = docSelection.value;
  if (!sel || !canAnnotateAttachment.value) return;
  if (sel.overlapId !== null) {
    openDocEditorById(sel.overlapId);
    return;
  }
  if (!canAddCurrentTarget.value) return;
  docEditor.value = {
    id: null,
    quote: sel.quote,
    draft: "",
    start: sel.start,
    end: sel.end,
    lineStart: sel.lineStart,
    lineEnd: sel.lineEnd,
    heading: sel.heading,
    diffSide: sel.diffSide,
    anchorLeft: sel.anchorLeft,
    anchorTop: sel.anchorTop,
    anchorBottom: sel.anchorBottom,
  };
  docSelection.value = null;
  window.getSelection()?.removeAllRanges();
  void nextTick(() => docEditorInput.value?.focus({ preventScroll: true }));
}

function openDocEditorById(noteId: number) {
  if (!canAnnotateAttachment.value) return;
  const hit = currentDocNotes.value.find((n) => n.id === noteId);
  if (!hit) return;
  docSelection.value = null;
  docEditor.value = {
    id: hit.id,
    quote: hit.quote,
    draft: hit.note,
    start: hit.start,
    end: hit.end,
    lineStart: hit.lineStart,
    lineEnd: hit.lineEnd,
    heading: hit.heading,
    diffSide: hit.diffSide,
    anchorLeft: (body.value?.scrollLeft ?? 0) + 12,
    anchorTop: (body.value?.scrollTop ?? 0) + 12,
    anchorBottom: (body.value?.scrollTop ?? 0) + 32,
  };
  void nextTick(() => docEditorInput.value?.focus({ preventScroll: true }));
}

function openDiffLineAnnotation(lineNumber: number) {
  const hit = currentDocNotes.value.find((n) => n.lineStart && lineNumber >= n.lineStart && lineNumber <= (n.lineEnd ?? n.lineStart));
  if (!hit) return;
  if (canAnnotateAttachment.value) {
    openDocEditorById(hit.id);
  } else if (attachmentAnnotations?.readonly) {
    docReadonlyNote.value = {
      number: currentDocNotes.value.indexOf(hit) + 1,
      quote: hit.quote,
      note: hit.note,
      top: (body.value?.scrollTop ?? 0) + 12,
    };
  }
}

function saveDocEditor() {
  const ed = docEditor.value;
  if (!ed || !attachmentAnnotations || !currentTarget.value) return;
  const text = ed.draft.trim();
  if (!text) return;
  if (ed.id !== null) {
    attachmentAnnotations.updateTextNote(ed.id, text);
  } else {
    attachmentAnnotations.addTextNote({
      target: currentTarget.value,
      viewMode: currentDocViewMode.value,
      quote: ed.quote,
      note: text,
      lineStart: ed.lineStart,
      lineEnd: ed.lineEnd,
      heading: ed.heading,
      diffSide: ed.diffSide,
      start: ed.start,
      end: ed.end,
    });
  }
  docEditor.value = null;
  void nextTick(() => reapplyDocHighlights());
}

function deleteDocEditor() {
  const ed = docEditor.value;
  if (!ed || ed.id === null || !attachmentAnnotations) return;
  attachmentAnnotations.removeTextNote(ed.id);
  docEditor.value = null;
  void nextTick(() => reapplyDocHighlights());
}

function onDocEditorKeydown(event: KeyboardEvent) {
  if (event.isComposing || event.keyCode === 229) return;
  if (event.key === "Escape") {
    event.preventDefault();
    event.stopPropagation();
    docEditor.value = null;
  } else if (event.key === "Enter" && (primaryModifierPressed(event) || !event.shiftKey)) {
    event.preventDefault();
    event.stopPropagation();
    saveDocEditor();
  }
}

function onBodyClick(event: MouseEvent) {
  const target = event.target as Element | null;
  const markEl = target?.closest<HTMLElement>(`mark[${annotationsEngine.ID_ATTR}]`);
  if (markEl) {
    const id = Number(markEl.getAttribute(annotationsEngine.ID_ATTR));
    if (Number.isInteger(id)) {
      if (canAnnotateAttachment.value) {
        event.preventDefault();
        event.stopPropagation();
        openDocEditorById(id);
        return;
      }
      if (attachmentAnnotations?.readonly) {
        event.preventDefault();
        event.stopPropagation();
        const hit = currentDocNotes.value.find((n) => n.id === id);
        if (hit) {
          docReadonlyNote.value = {
            number: currentDocNotes.value.indexOf(hit) + 1,
            quote: hit.quote,
            note: hit.note,
            top: (body.value?.scrollTop ?? 0) + 12,
          };
        }
        return;
      }
    }
  }
  if (docReadonlyNote.value && !target?.closest(".doc-an-readonly")) {
    docReadonlyNote.value = null;
  }
  if (docEditor.value && !target?.closest(".doc-an-editor, .doc-an-fab") && !docEditor.value.draft.trim()) {
    docEditor.value = null;
  }
}

// Fulfill jump-to-annotation requests from the unified drawer.
watch(
  [() => attachmentAnnotations?.pendingLocate.value, currentTargetKey, previewContent, previewLoading, activeBlock],
  async ([locate, key, content, loading, block]) => {
    if (!locate || !attachmentAnnotations || loading || key !== locate.targetKey) return;
    if (!block && !content) return;
    if (locate.kind === "image") {
      if (locate.markId) attachmentAnnotations.pulseMark(locate.markId);
      attachmentAnnotations.clearPendingLocate(locate.token);
      return;
    }
    if (locate.kind === "html") {
      if (block?.kind === "html" && blockMode.value) {
        blockMode.value = false;
        await nextTick();
      } else if (!block && canToggle.value && currentReadingState.value?.raw) {
        currentReadingState.value.raw = false;
        await nextTick();
      }
      await nextTick();
      if (locate.htmlEntryId) {
        htmlSurfaceRef.value?.focusAnnotation(locate.htmlEntryId);
      }
      attachmentAnnotations.clearPendingLocate(locate.token);
      return;
    }
    if (!content) return;
    if (locate.viewMode && canToggle.value && currentReadingState.value) {
      const wantRaw = locate.viewMode === "raw";
      if (currentReadingState.value.raw !== wantRaw) {
        currentReadingState.value.raw = wantRaw;
        await nextTick();
      }
    }
    await nextTick();
    reapplyDocHighlights();
    const root = docHighlightRoot();
    if (sourcePreviewRef.value && locate.noteId !== undefined) {
      // A pending file/mode scroll restore must not overwrite the explicit jump.
      if (sourcePreviewRef.value.scrollToNote(locate.noteId, true)) restoreVersion++;
    } else if (root && locate.noteId !== undefined) {
      annotationsEngine.scrollToNote(root, locate.noteId, true);
    } else if (content.kind === "diff" && !raw.value && locate.lineStart && body.value) {
      const targetRow = body.value.querySelector<HTMLElement>(
        `.attachment-diff-line[data-new-line="${locate.lineStart}"], .attachment-diff-line[data-old-line="${locate.lineStart}"]`,
      );
      targetRow?.scrollIntoView({ block: "center" });
    }
    attachmentAnnotations.clearPendingLocate(locate.token);
  },
  { flush: "post" },
);

function onPanelKeydown(event: KeyboardEvent) {
  if (event.isComposing || event.keyCode === 229) return;
  const tag = (event.target as HTMLElement | null)?.tagName;
  const inInput = tag === "TEXTAREA" || tag === "INPUT";
  if (event.key === "Escape") {
    if (docEditor.value) {
      docEditor.value = null;
      event.preventDefault();
      event.stopPropagation();
      return;
    }
    if (docReadonlyNote.value) {
      docReadonlyNote.value = null;
      event.preventDefault();
      event.stopPropagation();
      return;
    }
    if (attachmentAnnotations?.activeMarkId.value) {
      attachmentAnnotations.activeMarkId.value = null;
      event.preventDefault();
      event.stopPropagation();
      return;
    }
    if (attachmentAnnotations && attachmentAnnotations.activeTool.value !== "browse") {
      attachmentAnnotations.activeTool.value = "browse";
      event.preventDefault();
      event.stopPropagation();
      return;
    }
    if (attachmentAnnotations && attachmentAnnotations.activeHtmlTool.value !== "browse") {
      attachmentAnnotations.activeHtmlTool.value = "browse";
      event.preventDefault();
      event.stopPropagation();
      return;
    }
  }
  if (!inInput && isRenderedHtmlActive.value && canAnnotateAttachment.value && attachmentAnnotations) {
    if (!event.metaKey && !event.ctrlKey && !event.altKey) {
      const k = event.key.toLowerCase();
      if (k === "1" || k === "v") { attachmentAnnotations.activeHtmlTool.value = "browse"; event.preventDefault(); return; }
      if (k === "2" || k === "e") { attachmentAnnotations.activeHtmlTool.value = "element"; event.preventDefault(); return; }
      if (k === "3" || k === "b") { attachmentAnnotations.activeHtmlTool.value = "area"; event.preventDefault(); return; }
      if (k === "4" || k === "t") { attachmentAnnotations.activeHtmlTool.value = "text"; event.preventDefault(); return; }
    }
  }
  if (!inInput && previewContent.value?.kind === "image" && canAnnotateAttachment.value && currentTarget.value && attachmentAnnotations) {
    if (primaryModifierPressed(event) && event.key.toLowerCase() === "z" && !event.shiftKey) {
      if (attachmentAnnotations.undoImageMark(currentTarget.value)) {
        event.preventDefault();
        event.stopPropagation();
      }
      return;
    }
    if (!event.metaKey && !event.ctrlKey && !event.altKey) {
      const k = event.key.toLowerCase();
      if (k === "1" || k === "v") { attachmentAnnotations.activeTool.value = "browse"; event.preventDefault(); }
      else if (k === "2" || k === "b") { attachmentAnnotations.activeTool.value = "box"; event.preventDefault(); }
      else if (k === "3" || k === "a") { attachmentAnnotations.activeTool.value = "arrow"; event.preventDefault(); }
      else if (k === "4" || k === "p") { attachmentAnnotations.activeTool.value = "pin"; event.preventDefault(); }
    }
  }
}

watch([previewKey, raw], () => {
  docReadonlyNote.value = null;
});
const remoteDocumentImages = computed<RemoteDocumentImages | undefined>(() => {
  if (!isRemoteAttachment.value || activeBlock.value || !previewFile.value || previewIndex.value === null || remoteReadOnly?.value) return;
  return {
    requestId: ownerId.value, parentIndex: previewIndex.value,
    openImage: (index, file) => visitRemoteDocumentImage?.(index, file),
    cachedUrls: remoteCachedImageUrls,
  };
});
const documentImages = computed(() => {
  if (isRemoteAttachment.value || activeBlock.value || !previewFile.value || !ownerProject?.value) return;
  return { directory: directoryOf(previewFile.value.path), project: ownerProject.value, requestId: ownerId.value };
});

function markdownClick(event: MouseEvent) {
  const image = (event.target as Element).closest<HTMLImageElement>("img[data-local-image]");
  if (documentImages.value && image?.dataset.localImage && image.naturalWidth && !image.closest("a")) {
    event.preventDefault();
    activateLink(image.dataset.localImage, event, true);
    return;
  }
  const anchor = (event.target as Element)?.closest("a"); if (!anchor) return;
  event.preventDefault(); const href = anchor.getAttribute("href") ?? "";
  if (activeBlock.value && !anchor.hasAttribute("data-local-file")) {
    handleMarkdownLinkClick(event, "", !isRemoteAttachment.value);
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
function onImagePreviewContextMenu(event: MouseEvent) {
  if (!fileActions.value && !remoteActions.value) return;
  if ((event.target as Element | null)?.closest?.(".attachment-image-controls, button, input, textarea")) return;
  event.preventDefault();
  if (hasReplyFileActions.value) replyPreviewFileActions!.showMenu();
  else showPreviewMenu();
}
</script>
<template>
  <!-- A todo the text refers to: its own body; none of the file controls apply. -->
  <aside v-if="activeTodoId" ref="panel" class="attachment-preview todo-ref-view" :aria-label="t('popup.todoRef.title')">
    <header class="attachment-preview-toolbar" data-find-skip data-tauri-drag-region>
      <button v-if="persistent" type="button" class="workspace-back" @click="stopPreview()">‹ {{ t("popup.workspace.back") }}</button>
      <span class="attachment-preview-title" data-tauri-drag-region>
        <button v-if="canGoBack" type="button" class="attachment-preview-back" :title="t('popup.preview.back')" :aria-label="t('popup.preview.back')" @click="goBack()">‹ {{ t('popup.preview.back') }}</button>
        <span class="attachment-preview-name" data-tauri-drag-region>{{ t('popup.todoRef.title') }}</span>
      </span>
      <div class="attachment-preview-actions" data-tauri-drag-region>
        <button type="button" :aria-label="t('popup.preview.close')" @click="stopPreview()">×</button>
      </div>
    </header>
    <FindBar v-if="find && findActive && findScope === 'attachment'" :find="find" :preview-open="true" />
    <TodoRefPanel :id="activeTodoId" :key="previewKey" :owner-project="ownerProject" :submit-with-bare-enter="submitWithBareEnter" />
  </aside>
  <aside v-else ref="panel" class="attachment-preview" :aria-label="t('popup.preview.title')" @keydown="onPanelKeydown">
    <!-- Explicit regions preserve the pointer behavior of controls and preview content. -->
    <header class="attachment-preview-toolbar" data-find-skip data-tauri-drag-region>
      <button v-if="persistent" type="button" class="workspace-back" @click="stopPreview()">‹ {{ t("popup.workspace.back") }}</button>
      <span class="attachment-preview-title" data-tauri-drag-region>
        <button v-if="canGoBack" type="button" class="attachment-preview-back" :title="t('popup.preview.back')" :aria-label="t('popup.preview.back')" @click="goBack()">‹ {{ t('popup.preview.back') }}</button>
        <button v-if="pickable" type="button" class="attachment-preview-name attachment-preview-picker" aria-haspopup="menu" :aria-expanded="!!picker"
          :title="previewName ?? undefined" :aria-label="`${previewName ?? ''}, ${t('popup.preview.switchFile')}`"
          @click="togglePicker($event)" @keydown.down.prevent.stop="togglePicker($event, true)">
          <span>{{ previewName }}</span>
          <svg viewBox="0 0 12 12" aria-hidden="true"><path d="m2.5 4.5 3.5 3.4 3.5-3.4" /></svg>
        </button>
        <span v-else class="attachment-preview-name-stack" data-tauri-drag-region>
          <span class="attachment-preview-name" :title="previewName || t('popup.replyImage')" data-tauri-drag-region>{{ previewName || t('popup.replyImage') }}</span>
          <span v-if="previewOriginLabel" class="attachment-preview-origin" :title="previewOriginLabel" data-tauri-drag-region>{{ previewOriginLabel }}</span>
        </span>
        <span v-if="!isInlineBlockPreview && (!persistent || canToggle)" class="attachment-preview-mode-slot" data-tauri-drag-region>
          <button v-if="canToggle" type="button" class="attachment-preview-mode" @click="toggleRaw">{{ t(raw ? 'popup.preview.rendered' : 'popup.preview.raw') }}</button>
        </span>
      </span>
      <div class="attachment-preview-actions" data-tauri-drag-region>
        <!-- A file the text links to is shown on its own: there is nothing to step through. -->
        <template v-if="!isLinkedPreview && !isInlineBlockPreview && (!persistent || previewCount > 1)">
          <span class="attachment-preview-count" data-tauri-drag-region>{{ previewPosition + 1 }} / {{ previewCount }}</span>
          <button type="button" :disabled="previewPosition === 0" :aria-label="t('popup.prev')" @click="showPreview(previewOrder[previewPosition - 1])">‹</button>
          <button type="button" :disabled="previewPosition === previewCount - 1" :aria-label="t('popup.next')" @click="showPreview(previewOrder[previewPosition + 1])">›</button>
        </template>
        <button v-if="findSupported && !isReplyPreview && (activeBlock?.kind !== 'mermaid' || blockMode)" type="button" class="attachment-preview-find" :title="t('popup.find.attachmentShortcut')" :aria-label="t('popup.find.attachmentShortcut')" @click="openFind(true, 'attachment')">
          <svg viewBox="0 0 24 24" width="14" height="14" fill="none" stroke="currentColor" stroke-width="2" aria-hidden="true"><circle cx="10" cy="10" r="7"/><path d="m15 15 6 6"/></svg>
        </button>
        <button v-if="sourceContent && currentReadingState" type="button" class="attachment-preview-wrap"
          :aria-pressed="currentReadingState.wrap" @click="currentReadingState.wrap = !currentReadingState.wrap">{{ t('common.wideBlock.wrap') }}</button>
        <template v-if="activeBlock">
          <button v-if="activeBlock.kind !== 'table' || (activeBlock.rows !== 0 && !activeBlock.gridOnly)" type="button" class="block-mode" :aria-pressed="blockMode" @click="blockMode = !blockMode">{{ blockModeLabel }}</button>
          <button type="button" class="block-copy" @click="copyBlock">{{ blockCopyLabel || t('common.wideBlock.copy') }}</button>
        </template>
        <button v-if="fileActions" type="button" class="attachment-preview-open" :disabled="previewLoading || (!hasReplyFileActions && primaryBrowser && browserOpening)" :aria-busy="!hasReplyFileActions && primaryBrowser && browserOpening" @click="hasReplyFileActions ? replyPreviewFileActions!.open() : openPreviewFile()">{{ t(!hasReplyFileActions && primaryBrowser ? 'popup.preview.openBrowser' : 'popup.preview.open') }}</button>
        <button v-if="fileActions" type="button" :aria-label="t('popup.preview.more')" @click="hasReplyFileActions ? replyPreviewFileActions!.showMenu() : showPreviewMenu()">⋯</button>
        <button
          v-if="remoteActions && !remoteUnavailableReason"
          type="button"
          class="attachment-preview-open"
          :disabled="previewLoading || remoteDownloading"
          :aria-busy="remoteDownloading"
          @click="downloadRemoteAttachment()"
        >{{ t(remoteDownloading ? 'popup.preview.downloading' : 'popup.preview.download') }}</button>
        <button v-if="remoteActions" type="button" :aria-label="t('popup.preview.more')" @click="showPreviewMenu()">⋯</button>
        <button type="button" :aria-label="t('popup.preview.close')" @click="stopPreview()">×</button>
      </div>
    </header>
    <InboxRowMenu v-if="picker && pickable && previewList" v-bind="picker" align-start modal persistent :row-actions="false" menu-class="ws-menu attachment-picker" @close="picker = null">
      <div class="irm-title">{{ t("popup.attachments", { n: previewList.length }) }}</div>
      <button v-for="{ file, index: i } in pickerEntries" :key="i" type="button" role="menuitemradio" class="irm-item"
        :aria-checked="i === previewIndex" :class="{ missing: file.missing }" :data-attachment-index="i" @click="pick(i)">
        <svg class="irm-check" viewBox="0 0 16 16" aria-hidden="true"><path v-if="i === previewIndex" d="M2.5 8.5 6 12 13.5 4.5" /></svg>
        <span class="att-icon" :class="{ 'is-image': file.thumb }">
          <img v-if="file.thumb" :src="file.thumb" alt="" />
          <svg v-else viewBox="0 0 24 24" fill="none" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
            <path d="M14 3v4a1 1 0 0 0 1 1h4" />
            <path d="M17 21H7a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h7l5 5v11a2 2 0 0 1-2 2z" />
          </svg>
        </span>
        <span class="att-name">{{ file.name }}</span>
        <b v-if="file.notes > 0" class="att-notes" :title="t('popup.annotations.listTitle', { n: file.notes })">{{ file.notes }}</b>
        <small>{{ file.missing ? t("popup.preview.missing") : file.size }}</small>
      </button>
    </InboxRowMenu>
    <FindBar v-if="find && findActive && findScope === 'attachment'" :find="find" :preview-open="true"
      :open-original="!isRemoteAttachment && previewFile ? () => openFile(previewFile!) : undefined" />
    <p v-if="fileActions && previewActionError" class="attachment-preview-notice" role="alert">{{ t('popup.preview.actionFailed') }}</p>
    <p v-if="fileActions && browserActionError && browserErrorIndex === previewIndex" class="attachment-preview-notice" role="alert">{{ t(`popup.preview.${browserActionError}`) }} <button type="button" @click="previewFile && openFile(previewFile)">{{ t('popup.preview.openOriginal') }}</button></p>
    <p v-if="currentRemoteSavedNotice" class="attachment-preview-notice attachment-preview-saved-notice" role="status">
      <span>{{ t('popup.preview.savedTo', { name: currentRemoteSavedNotice.fileName }) }}</span>
      <button type="button" @click="revealRemoteSaved()">{{ t(`popup.preview.reveal.${desktopPlatform}`) }}</button>
      <button type="button" class="notice-dismiss" :aria-label="t('popup.preview.close')" @click="dismissRemoteSavedNotice()">×</button>
    </p>
    <p v-if="remoteActions && remoteDownloadError" class="attachment-preview-notice" role="alert">{{ t(`popup.preview.${remoteDownloadError}`) }}</p>
    <template v-if="activeBlock">
      <InlineBlockMermaidPreview v-if="activeBlock.kind === 'mermaid' && currentReadingState" :view="currentReadingState.image" v-show="!blockMode" :key="`diagram-${activeBlock.id}`" :source="activeBlock.text" @failed="blockMode = true" />
      <HtmlAnnotationSurface
        v-else-if="activeBlock.kind === 'html' && !blockMode"
        ref="htmlSurfaceRef"
        :key="`html-${activeBlock.id}`"
        :source="activeBlock.text"
        :title="activeBlock.title"
        :presentation="activeBlock.htmlPreview === 'auto' ? 'seamless' : 'card'"
        :annotatable="canAnnotateAttachment"
        :readonly="attachmentAnnotations?.readonly ?? false"
        :tool="attachmentAnnotations?.activeHtmlTool.value ?? 'browse'"
        :entries="currentHtmlEntries"
        :active-entry-id="attachmentAnnotations?.activeHtmlEntryId.value ?? null"
        :can-add="canAddCurrentTarget"
        @update:tool="(tool) => attachmentAnnotations && (attachmentAnnotations.activeHtmlTool.value = tool)"
        @add-entry="(payload, viewport, note) => attachmentAnnotations && currentTarget && attachmentAnnotations.addHtmlEntry(currentTarget, payload, viewport, note)"
        @update-note="(id, note) => attachmentAnnotations && currentTarget && attachmentAnnotations.updateHtmlEntryNote(currentTarget, id, note)"
        @delete-entry="(id) => attachmentAnnotations && currentTarget && attachmentAnnotations.removeHtmlEntry(currentTarget, id)"
        @select-entry="(id) => attachmentAnnotations && (attachmentAnnotations.activeHtmlEntryId.value = id)"
        :enable-find="findSupported"
        @find-key="onHtmlFindKey"
      />
      <div v-if="(activeBlock.kind !== 'mermaid' && activeBlock.kind !== 'html') || blockMode" :key="activeBlock.id" ref="body" class="attachment-preview-body" tabindex="0" @scroll.passive="saveScroll()">
        <InlineBlockTable v-if="activeBlock.kind === 'table'" :html="activeBlock.html" :card="blockMode"
          @click="markdownClick" @contextmenu="markdownContextMenu" />
        <pre v-else class="attachment-preview-text inline-block-code" :class="{ 'is-wrapped': activeBlock.kind === 'code' && blockMode }"><code v-if="expandedCodeHtml !== null" v-html="expandedCodeHtml" /><code v-else>{{ activeBlock.text }}</code></pre>
      </div>
    </template>
    <div v-else-if="previewLoading" class="attachment-preview-status" role="status" data-tauri-drag-region>{{ t('common.loading') }}</div>
    <div v-else-if="reason" class="attachment-preview-status" role="status" data-tauri-drag-region>
      <strong>{{ previewName || t('popup.replyImage') }}</strong><p>{{ t(`popup.preview.${reason}`) }}</p>
      <div v-if="(!isReplyPreview || hasReplyFileActions) && !isRemoteAttachment" class="attachment-preview-file-actions" data-tauri-drag-region>
        <button type="button" @click="hasReplyFileActions ? replyPreviewFileActions!.open() : (previewFile && openFile(previewFile))">{{ t('popup.preview.open') }}</button>
        <button type="button" @click="reveal()">{{ t(`popup.preview.reveal.${desktopPlatform}`) }}</button>
      </div>
      <div v-else-if="!isReplyPreview && isRemoteAttachment && !remoteUnavailableReason" class="attachment-preview-file-actions" data-tauri-drag-region>
        <button type="button" :disabled="remoteDownloading" @click="downloadRemoteAttachment()">{{ t(remoteDownloading ? 'popup.preview.downloading' : 'popup.preview.download') }}</button>
        <button type="button" :disabled="remoteDownloading" @click="saveRemoteAttachmentAs()">{{ t('popup.preview.saveAs') }}</button>
      </div>
      <p v-if="actionError" role="alert">{{ t('popup.preview.actionFailed') }}</p>
    </div>
    <AttachmentImagePreview
      v-else-if="previewContent?.kind === 'image' && currentReadingState"
      :key="previewKey"
      v-bind="previewContent"
      :name="previewName || t('popup.replyImage')"
      :state="currentReadingState.image"
      :draggable="(!isReplyPreview || hasReplyFileActions) && (!isRemoteAttachment || currentRemoteReady)"
      :annotatable="canAnnotateAttachment"
      :readonly-annotations="attachmentAnnotations?.readonly ?? false"
      :marks="currentImageMarks"
      :tool="attachmentAnnotations?.activeTool.value ?? 'browse'"
      :active-mark-id="attachmentAnnotations?.activeMarkId.value ?? null"
      :flash-mark-id="attachmentAnnotations?.flashMarkId.value ?? null"
      :can-undo="canUndoCurrentImage"
      :can-add="canAddCurrentTarget"
      @update:tool="(tool) => attachmentAnnotations && (attachmentAnnotations.activeTool.value = tool)"
      @add-mark="(geom) => attachmentAnnotations && currentTarget && attachmentAnnotations.addImageMark(currentTarget, geom)"
      @update-note="(id, note) => attachmentAnnotations && currentTarget && attachmentAnnotations.updateImageMarkNote(currentTarget, id, note)"
      @update-geometry="(id, geom) => attachmentAnnotations && currentTarget && attachmentAnnotations.updateImageMarkGeometry(currentTarget, id, geom)"
      @delete-mark="(id) => attachmentAnnotations && currentTarget && attachmentAnnotations.removeImageMark(currentTarget, id)"
      @select-mark="(id) => attachmentAnnotations && (attachmentAnnotations.activeMarkId.value = id)"
      @undo="() => attachmentAnnotations && currentTarget && attachmentAnnotations.undoImageMark(currentTarget)"
      @drag="hasReplyFileActions ? replyPreviewFileActions!.onDragStart($event) : (previewFile && onAttachmentDragStart(previewFile, $event))"
      @contextmenu="onImagePreviewContextMenu"
      @error="imageFailed = true"
    />
    <template v-else-if="previewContent?.kind === 'native'">
      <p v-if="previewContent.imageCount" class="attachment-preview-notice">{{ t('popup.preview.multipleImages', { n: previewContent.imageCount }) }}</p>
      <div ref="nativeBody" class="attachment-preview-body attachment-preview-native" :aria-label="t('popup.preview.system')"></div>
    </template>
    <HtmlAnnotationSurface
      v-else-if="previewContent?.kind === 'html' && !raw"
      ref="htmlSurfaceRef"
      :key="`html-file-${previewKey}`"
      :source="previewContent.text"
      :title="previewName || t('common.htmlPreview.title')"
      :annotatable="canAnnotateAttachment"
      :readonly="attachmentAnnotations?.readonly ?? false"
      :tool="attachmentAnnotations?.activeHtmlTool.value ?? 'browse'"
      :entries="currentHtmlEntries"
      :active-entry-id="attachmentAnnotations?.activeHtmlEntryId.value ?? null"
      :can-add="canAddCurrentTarget"
      @update:tool="(tool) => attachmentAnnotations && (attachmentAnnotations.activeHtmlTool.value = tool)"
      @add-entry="(payload, viewport, note) => attachmentAnnotations && currentTarget && attachmentAnnotations.addHtmlEntry(currentTarget, payload, viewport, note)"
      @update-note="(id, note) => attachmentAnnotations && currentTarget && attachmentAnnotations.updateHtmlEntryNote(currentTarget, id, note)"
      @delete-entry="(id) => attachmentAnnotations && currentTarget && attachmentAnnotations.removeHtmlEntry(currentTarget, id)"
      @select-entry="(id) => attachmentAnnotations && (attachmentAnnotations.activeHtmlEntryId.value = id)"
      :enable-find="findSupported"
      @find-key="onHtmlFindKey"
    />
    <div
      v-else
      ref="body"
      class="attachment-preview-body"
      tabindex="0"
      @scroll.passive="saveScroll()"
      @mouseup="refreshDocSelection"
      @keyup="refreshDocSelection"
      @click="onBodyClick"
      @markdown-content-updated="onBodyContentUpdated"
    >
      <p v-if="previewContent?.kind === 'text' && previewContent.degraded" class="attachment-preview-notice" data-testid="attachment-degraded-notice">{{ t('popup.preview.degraded') }}</p>
      <AttachmentSourcePreview
        v-if="sourceContent" ref="sourcePreviewRef" :key="previewKey"
        :text="sourceContent.text" :filename="previewName"
        :language="sourceContent.kind === 'text' ? undefined : sourceContent.kind"
        :viewport="body" :wrap="currentReadingState?.wrap ?? false"
        :notes="currentDocNotes" :draft="docEditor?.id === null ? docEditor : null"
      />
      <AttachmentMarkdownContent v-else-if="previewContent?.kind === 'markdown'" :key="previewIndex ?? 0" @click="markdownClick" @contextmenu="markdownContextMenu" :html="previewContent.html" :document-images="documentImages" :remote-document-images="remoteDocumentImages" :local-link-path="localLinkPath" />
      <template v-else-if="previewContent?.kind === 'diff'">
        <p v-if="previewContent.parsed.notice" class="attachment-preview-notice">{{ t('popup.preview.diffPlain') }}</p>
        <AttachmentDiffPreview
          :parsed="previewContent.parsed"
          :viewport="body"
          :top="top"
          :query="diffQuery"
          :case-sensitive="diffCaseSensitive"
          :current="diffCurrent"
          :annotated-lines="diffAnnotatedLines"
          @click-annotated-line="openDiffLineAnnotation"
        />
      </template>

      <!-- Floating selection-to-annotate pill inside document preview -->
      <button
        v-if="docSelection && canAnnotateAttachment"
        type="button"
        class="doc-an-fab"
        :style="{ left: `${docSelection.x}px`, top: `${docSelection.y}px` }"
        @mousedown.prevent
        @click.stop="startDocAnnotationFromSelection"
      >
        <svg viewBox="0 0 24 24" width="14" height="14" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
          <path d="M21 11.5a8.4 8.4 0 0 1-.9 3.8 8.5 8.5 0 0 1-7.6 4.7 8.4 8.4 0 0 1-3.8-.9L3 21l1.9-5.7a8.4 8.4 0 0 1-.9-3.8 8.5 8.5 0 0 1 4.7-7.6 8.4 8.4 0 0 1 3.8-.9h.5a8.5 8.5 0 0 1 8 8z" />
          <path d="M12 8.5v6M9 11.5h6" />
        </svg>
        {{ docSelection.overlapId !== null ? t('popup.annotations.edit') : t('popup.annotations.add') }}
      </button>

      <!-- Read-only document annotation popover when viewing historical attachments -->
      <div
        v-if="docReadonlyNote && attachmentAnnotations?.readonly"
        class="doc-an-editor doc-an-readonly"
        role="dialog"
        :aria-label="t('popup.annotations.dialog')"
        :style="{ left: '14px', top: `${docReadonlyNote.top}px` }"
        @click.stop
      >
        <div class="doc-an-ro-head">
          <span>{{ t('popup.sessionHistory.readonlyAnnotation', { n: docReadonlyNote.number }) }}</span>
          <button type="button" class="doc-an-ro-close" :aria-label="t('popup.preview.close')" @click="docReadonlyNote = null">×</button>
        </div>
        <div class="an-quote">{{ docReadonlyNote.quote }}</div>
        <pre class="doc-an-ro-text">{{ docReadonlyNote.note }}</pre>
      </div>

      <!-- Inline document annotation editor anchored directly beside the selected passage -->
      <div
        v-if="docEditor && canAnnotateAttachment"
        ref="docEditorCard"
        class="doc-an-editor"
        role="dialog"
        :aria-label="t('popup.annotations.dialog')"
        :style="docEditorPos ? { left: `${docEditorPos.x}px`, top: `${docEditorPos.y}px` } : { opacity: 0, pointerEvents: 'none' }"
        @click.stop
      >
        <div class="doc-an-editor-quote">{{ docEditor.quote.slice(0, 120) }}</div>
        <textarea
          ref="docEditorInput"
          v-model="docEditor.draft"
          class="doc-an-editor-input"
          rows="2"
          :maxlength="MAX_ATTACHMENT_NOTE_CHARS"
          :placeholder="t('popup.annotations.placeholder')"
          @keydown="onDocEditorKeydown"
        ></textarea>
        <div class="doc-an-editor-actions">
          <button v-if="docEditor.id !== null" type="button" class="doc-an-btn-danger" @click="deleteDocEditor">{{ t('popup.annotations.delete') }}</button>
          <span class="doc-an-spacer"></span>
          <button type="button" class="doc-an-btn" @click="docEditor = null">{{ t('popup.annotations.cancel') }}</button>
          <button type="button" class="doc-an-btn-primary" :disabled="!docEditor.draft.trim()" @click="saveDocEditor">{{ t('popup.annotations.save') }}</button>
        </div>
      </div>
    </div>
  </aside>
</template>
