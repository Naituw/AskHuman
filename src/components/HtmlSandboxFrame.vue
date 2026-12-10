<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref, watch } from "vue";
import { useI18n } from "vue-i18n";
import { convertFileSrc } from "@tauri-apps/api/core";
import { htmlSandboxRegister, htmlSandboxRelease, openPath } from "../lib/ipc";
import { effectiveColorScheme } from "../lib/theme";
import {
  parseAnnotatorSandboxMessage,
  type HtmlAnnotationTool,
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
} from "../lib/htmlSandbox";
import { parseFindSandboxMessage, type HtmlFindKey, type HtmlFindResult } from "../lib/htmlFind";

const props = withDefaults(
  defineProps<{
    source: string;
    mode?: "inline" | "panel";
    title?: string;
    enableAnnotator?: boolean;
    /** Let the host search inside the frame; panel previews do, inline cards do not. */
    enableFind?: boolean;
    tool?: HtmlAnnotationTool;
    readonly?: boolean;
    entries?: SandboxRenderEntry[];
    activeId?: string | null;
    draft?: SandboxDraftHighlight | null;
  }>(),
  {
    mode: "panel",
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
const documentUrl = ref("");
const inlineHeight = ref(HTML_INLINE_DEFAULT_HEIGHT);
const findEnabled = computed(() => props.enableFind ?? props.mode === "panel");

let activeNonce = "";
let activeToken: string | null = null;
let loadSeq = 0;
let disposed = false;
let lastLinkOpenedAt = 0;
let annotatorReady = false;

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

// ===== In-page find (the document searches itself; see lib/htmlFind.ts) =====
interface FindRequest {
  seq: number;
  message: Record<string, unknown>;
  resolve: (result: HtmlFindResult | null) => void;
}
interface FindQuery {
  query: string;
  caseSensitive: boolean;
  current: number;
}

let findReady = false;
let findSeq = 0;
// The one request awaiting an answer: a newer one supersedes it, and it is (re)sent once the document is ready.
let findRequest: FindRequest | null = null;
// The search the document should show; replayed quietly after a reload so highlights survive a theme switch.
let lastFind: FindQuery | null = null;
let replaySeq = -1;
let selectedText = "";

function postFind(message: Record<string, unknown>) {
  const win = frame.value?.contentWindow;
  if (!win || !activeNonce) return;
  win.postMessage({ ...message, nonce: activeNonce }, "*");
}

function settleFind(result: HtmlFindResult | null) {
  const request = findRequest;
  findRequest = null;
  request?.resolve(result);
}

function requestFind(message: Record<string, unknown>): Promise<HtmlFindResult | null> {
  settleFind(null);
  const seq = ++findSeq;
  return new Promise((resolve) => {
    findRequest = { seq, message: { ...message, seq }, resolve };
    if (findReady) postFind(findRequest.message);
  });
}

function replayFind(query: FindQuery) {
  replaySeq = ++findSeq;
  postFind({ type: "ah-html-find", seq: replaySeq, ...query, navigate: false });
}

function find(query: string, caseSensitive: boolean, navigate: boolean, current: number) {
  if (!findEnabled.value) return Promise.resolve(null);
  lastFind = { query, caseSensitive, current };
  return requestFind({ type: "ah-html-find", query, caseSensitive, navigate, current });
}

function findGo(delta: number) {
  if (!findEnabled.value || !lastFind) return Promise.resolve(null);
  return requestFind({ type: "ah-html-find-go", delta });
}

function findClear() {
  lastFind = null;
  settleFind(null);
  if (findReady) postFind({ type: "ah-html-find-clear" });
}

function onFindReady() {
  findReady = true;
  const pending = findRequest;
  // A reloaded document starts without matches: restore them before a pending step through them.
  if (lastFind && pending?.message.type !== "ah-html-find") replayFind(lastFind);
  if (pending) postFind(pending.message);
}

function onFindResult(seq: number, result: HtmlFindResult) {
  if (findRequest?.seq === seq) {
    if (lastFind) lastFind.current = result.current;
    settleFind(result);
  } else if (seq === replaySeq && lastFind) {
    lastFind.current = result.current;
  }
}

function findSelection() {
  return selectedText;
}

function focusFrame() {
  frame.value?.focus();
}

defineExpose({ focusAnnotation, find, findGo, findClear, findSelection, focusFrame });

function releaseCurrentToken() {
  if (activeToken) {
    const token = activeToken;
    activeToken = null;
    void htmlSandboxRelease(token).catch(() => {});
  }
}

async function rebuildDocument() {
  const seq = ++loadSeq;
  releaseCurrentToken();
  annotatorReady = false;
  findReady = false;
  selectedText = "";
  const nonce = createSandboxNonce();
  activeNonce = nonce;
  if (props.mode === "inline") {
    inlineHeight.value = HTML_INLINE_DEFAULT_HEIGHT;
  }
  const html = buildSandboxedHtmlDocument({
    source: props.source,
    theme: effectiveColorScheme.value,
    nonce,
    measureHeight: props.mode === "inline",
    enableAnnotator: props.enableAnnotator,
    enableFind: findEnabled.value,
  });
  const { url, token } = await registerSandboxUrl(html, htmlSandboxRegister, convertFileSrc);
  if (disposed || seq !== loadSeq) {
    if (token) void htmlSandboxRelease(token).catch(() => {});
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
  const found = findEnabled.value ? parseFindSandboxMessage(event.data, activeNonce) : null;
  if (found) {
    if (found.type === "findReady") onFindReady();
    else if (found.type === "findResult") onFindResult(found.seq, { total: found.total, current: found.current });
    else if (found.type === "findSelection") selectedText = found.text;
    else emit("findKey", found.key);
    return;
  }
  if (!props.enableAnnotator) return;
  const annotatorEvent = parseAnnotatorSandboxMessage(event.data, activeNonce);
  if (!annotatorEvent) return;
  if (annotatorEvent.type === "ready") {
    annotatorReady = true;
    syncTool();
    syncEntries();
  }
  emit("annotatorEvent", annotatorEvent);
}

watch(
  [() => props.source, () => props.mode, () => props.enableAnnotator, findEnabled, effectiveColorScheme],
  () => {
    void rebuildDocument();
  },
  { immediate: true },
);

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
});

onBeforeUnmount(() => {
  disposed = true;
  loadSeq += 1;
  window.removeEventListener("message", onWindowMessage);
  settleFind(null);
  releaseCurrentToken();
});
</script>

<template>
  <iframe
    ref="frame"
    class="html-sandbox-frame"
    :class="mode === 'inline' ? 'is-inline' : 'is-panel'"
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
