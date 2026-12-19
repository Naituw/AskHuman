<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref, watch } from "vue";
import { htmlSelectionAction } from "../lib/htmlSelection";
import { useI18n } from "vue-i18n";
import { convertFileSrc } from "@tauri-apps/api/core";
import { htmlSandboxRegister, htmlSandboxRelease, openPath } from "../lib/ipc";
import { effectiveColorScheme } from "../lib/theme";
import {
  parseAnnotatorSandboxMessage,
  type HtmlAnnotationTool,
  type HtmlTextPick,
  type HtmlSandboxAnnotatorMessage,
  type SandboxDraftHighlight,
  type SandboxRenderEntry,
} from "../lib/htmlAnnotations";
import {
  buildSandboxedHtmlDocument,
  createSandboxNonce,
  HTML_INLINE_DEFAULT_HEIGHT,
  HTML_LINK_COOLDOWN_MS,
  parseSandboxMessage,
  registerSandboxUrl,
  type HtmlPresentation,
} from "../lib/htmlSandbox";
import { readHostSandboxTokens } from "../lib/htmlSandboxTokens";
import type { HtmlFindKey } from "../lib/htmlFind";
import { createHtmlFindClient } from "../lib/htmlFindClient";

const props = withDefaults(
  defineProps<{
    source: string;
    mode?: "inline" | "panel";
    /**
     * `card`: the page as it was written, on paper like a browser tab. `seamless`: it takes the app's colours and type
     * and sits on the surface behind it (the expanded view of an automatic preview).
     */
    presentation?: HtmlPresentation;
    title?: string;
    enableAnnotator?: boolean;
    offerSelection?: boolean;
    /** Let the host search inside the frame; on by default in panel mode only. */
    enableFind?: boolean;
    tool?: HtmlAnnotationTool;
    readonly?: boolean;
    entries?: SandboxRenderEntry[];
    activeId?: string | null;
    draft?: SandboxDraftHighlight | null;
  }>(),
  {
    mode: "panel",
    presentation: "card",
    enableAnnotator: false,
    enableFind: undefined,
    tool: "browse",
    readonly: false,
    entries: () => [],
    activeId: null,
    draft: null,
  },
);

const emit = defineEmits<{
  heightChange: [height: number];
  annotatorEvent: [event: HtmlSandboxAnnotatorMessage];
  /** A find shortcut typed inside the frame, where the host document cannot see it. */
  findKey: [key: HtmlFindKey];
}>();

const { t } = useI18n();
const frame = ref<HTMLIFrameElement | null>(null);
const documentUrl = ref<string | null>();
const inlineHeight = ref(HTML_INLINE_DEFAULT_HEIGHT);
const findEnabled = computed(() => props.enableFind ?? props.mode === "panel");
const loadSeq = ref(0);

let activeNonce = "";
let activeToken: string | null = null;
let mounted = false;
let lastLinkOpenedAt = 0;
let annotatorReady = false;
let pendingSelection: HtmlTextPick | undefined;
const canOffer = () => !!props.offerSelection && !props.readonly && props.tool === "browse";
const selection = htmlSelectionAction(t("popup.annotations.add"), canOffer);

function openSelection(pick: HtmlTextPick) {
  if (!annotatorReady) {
    pendingSelection = pick;
    return;
  }
  pendingSelection = undefined;
  postToFrame({ type: "ah-html-open-selection", pick: { ...pick, bbox: { ...pick.bbox }, anchorRect: { ...pick.anchorRect }, viewport: { ...pick.viewport } } });
}

watch(canOffer, allowed => { if (!allowed) selection.clear(); });

function postToFrame(payload: Record<string, unknown>) {
  const win = frame.value?.contentWindow;
  if (!win || !activeNonce || !annotatorReady) return;
  win.postMessage({ ...payload, nonce: activeNonce }, "*");
}

function syncTool() {
  if (!props.enableAnnotator) return;
  postToFrame({
    type: "ah-html-set-tool",
    tool: props.readonly ? "browse" : props.tool,
    readonly: props.readonly,
  });
}

function syncEntries() {
  if (!props.enableAnnotator) return;
  postToFrame({
    type: "ah-html-sync-annotations",
    entries: props.entries.map((e) => ({ ...e, bbox: e.bbox ? { ...e.bbox } : undefined })),
    activeId: props.activeId ?? null,
    draft: props.draft ? { kind: props.draft.kind, bbox: { ...props.draft.bbox } } : null,
  });
}

function focusAnnotation(id: string) {
  postToFrame({ type: "ah-html-focus-annotation", id });
}

// ===== In-page find (the document searches itself; see lib/htmlFind.ts and lib/htmlFindClient.ts) =====
const findClient = createHtmlFindClient({
  target: () => frame.value?.contentWindow ?? null,
  nonce: () => activeNonce,
  enabled: () => findEnabled.value && !!activeNonce,
  onKey: (key) => emit("findKey", key),
});
const { find, findGo, findClear, findSelection } = findClient;

function focusFrame() {
  frame.value?.focus();
}

defineExpose({ openSelection, focusAnnotation, find, findGo, findClear, findSelection, focusFrame });

function releaseCurrentToken() {
  if (activeToken) {
    const token = activeToken;
    activeToken = null;
    void htmlSandboxRelease(token).catch(() => {});
  }
}

async function rebuildDocument(seq: number) {
  const nonce = createSandboxNonce();
  activeNonce = nonce;
  // The paper of the page that is going away says nothing about the next one; it reports its own.
  if (frame.value) frame.value.style.backgroundColor = "";
  if (props.mode === "inline") {
    inlineHeight.value = HTML_INLINE_DEFAULT_HEIGHT;
  }
  const theme = effectiveColorScheme.value;
  const html = () => buildSandboxedHtmlDocument({
    source: props.source,
    theme,
    nonce,
    measureHeight: props.mode === "inline",
    presentation: props.presentation,
    hostTokens: readHostSandboxTokens(frame.value?.parentElement ?? frame.value, theme),
    enableAnnotator: props.enableAnnotator,
    enableFind: findEnabled.value,
  });
  const { url, token } = await registerSandboxUrl(html, htmlSandboxRegister, convertFileSrc);
  if (!mounted || seq !== loadSeq.value) {
    if (token) void htmlSandboxRelease(token).catch(() => {});
    return;
  }
  if (!url) {
    activeNonce = "";
    pendingSelection = undefined;
    findClient.findClear();
    documentUrl.value = null;
    return;
  }
  activeToken = token;
  documentUrl.value = url;
}

function onWindowMessage(event: MessageEvent) {
  const iframe = frame.value;
  if (!iframe || event.source !== iframe.contentWindow) return;
  const parsed = parseSandboxMessage(event.data, activeNonce);
  if (parsed) {
    if (parsed.type === "canvas") {
      iframe.style.backgroundColor = parsed.color;
      return;
    }
    if (parsed.type === "height" && props.mode === "inline") {
      if (parsed.height !== inlineHeight.value) {
        inlineHeight.value = parsed.height;
        emit("heightChange", parsed.height);
      }
      return;
    }
    if (parsed.type === "openLink") {
      if (document.visibilityState === "hidden") return;
      const now = Date.now();
      if (now - lastLinkOpenedAt < HTML_LINK_COOLDOWN_MS) return;
      lastLinkOpenedAt = now;
      void openPath(parsed.href).catch(() => {});
    }
    return;
  }
  if (findClient.receive(event.data)) return;
  if (!props.enableAnnotator) return;
  const annotatorEvent = parseAnnotatorSandboxMessage(event.data, activeNonce);
  if (!annotatorEvent) return;
  if (annotatorEvent.type === "ready") {
    annotatorReady = true;
    syncTool();
    syncEntries();
    if (pendingSelection) openSelection(pendingSelection);
  } else if (annotatorEvent.type === "selection") {
    selection.receive(iframe, activeNonce, annotatorEvent);
    return;
  }
  emit("annotatorEvent", annotatorEvent);
}

const documentDeps = [
  () => props.source, () => props.mode, () => props.presentation, () => props.enableAnnotator, findEnabled, effectiveColorScheme,
] as const;

// Stop sending to the outgoing page before this update can deliver the next page's annotations.
watch(documentDeps, ([source], [prevSource]) => {
  if (!mounted) return;
  loadSeq.value += 1;
  annotatorReady = false;
  activeNonce = "";
  if (source !== prevSource) pendingSelection = undefined;
  selection.clear();
  findClient.reset();
  releaseCurrentToken();
}, { flush: "sync" });

// Coalesce mount and invalidations, even if the theme changes back within the same update.
watch(loadSeq, (seq) => {
  void rebuildDocument(seq);
}, { flush: "post" });

watch([() => props.tool, () => props.readonly], () => {
  syncTool();
});

watch(
  [() => props.entries, () => props.activeId, () => props.draft],
  () => {
    syncEntries();
  },
  { deep: true },
);

onMounted(() => {
  window.addEventListener("message", onWindowMessage);
  mounted = true;
  loadSeq.value += 1;
});

onBeforeUnmount(() => {
  mounted = false;
  window.removeEventListener("message", onWindowMessage);
  selection.clear();
  findClient.dispose();
  releaseCurrentToken();
});
</script>

<template>
  <pre v-if="documentUrl === null">{{ source }}</pre>
  <iframe
    v-else
    ref="frame"
    class="html-sandbox-frame"
    :class="[mode === 'inline' ? 'is-inline' : 'is-panel', { 'is-seamless': presentation === 'seamless' }]"
    sandbox="allow-scripts"
    referrerpolicy="no-referrer"
    :title="title || t('common.htmlPreview.title')"
    :src="documentUrl"
    :style="mode === 'inline' ? { height: `${inlineHeight}px` } : undefined"
  />
</template>

<style scoped>
.html-sandbox-frame {
  display: block;
  width: 100%;
  border: none;
  /* The page is drawn the way it was written, on paper like a browser tab (see lib/htmlSandbox.ts): what it leaves
     unset is black text on white, whatever the window's theme. White until the page reports the canvas its own colour
     scheme gives it, which is the dark one for a page that declares a dark scheme and leaves the canvas to the browser
     (the frame's inline `background-color`; a transparent window paints no canvas of its own for a frame). */
  background: #fff;
}
/* A seamless page has no paper: the surface behind the frame shows through it, as it does behind the message. */
.html-sandbox-frame.is-seamless {
  background: transparent;
}
.html-sandbox-frame.is-panel {
  flex: 1 1 auto;
  height: 100%;
  min-height: 0;
}
.html-sandbox-frame.is-inline {
  min-height: 80px;
}
</style>
