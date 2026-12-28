import { computed, nextTick, onBeforeUnmount, ref, watch, type Ref } from "vue";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { isMac } from "../../lib/platform";
import { applyFindMarks, clearFindMarks, findHighlightableRanges, scrollFindMarkIntoView, setCurrentFindMark } from "../../lib/findInDom";
import type { HtmlFindHandle, HtmlFindResult } from "../../lib/htmlFind";
import { DIFF_ROW_HEIGHT, diffFindMatches, type AttachmentFindAdapter, type AttachmentFindState, type AttachmentFindStatus, type DiffFindMatch } from "./attachmentFind";
import type { PanelContent } from "./useAttachments";
import type { SourceFindHandle } from "./AttachmentSourcePreview.vue";

let nativeGeneration = 0;
export function useAttachmentFind(deps: {
  requestId: Ref<string>; index: Ref<number | null>; content: Ref<PanelContent | null>;
  loading: Ref<boolean>; raw: Ref<boolean>; active: Ref<boolean>; enabled: Ref<boolean>;
  body: Ref<HTMLElement | null>; nativeBody: Ref<HTMLElement | null>; failed: Ref<string | null>;
  /** The mounted rendered-HTML preview, which searches inside its own sandboxed document. */
  html: Ref<HtmlFindHandle | null>;
  source?: Ref<SourceFindHandle | null>;
  restoreScroll: () => Promise<void>; syncNative: () => Promise<void>; setTop: (top: number) => void;
}) {
  const state = ref<AttachmentFindState>({ total: 0, current: -1, status: "ready" });
  const query = ref("");
  const caseSensitive = ref(false);
  const diffMatches = ref<DiffFindMatch[]>([]);
  let version = 0, disposed = false, pendingNavigation = false, nativeToken = 0, htmlAnswered = false;
  // The native view has given a final answer to a search of this file, and has not been given another one yet.
  let nativeAnswered = false, nativeBusy = false;
  let nativeSelection = "", marked: HTMLElement | null = null;
  let rememberedCurrent = -1;
  let unlisten: (() => void) | undefined;
  let listenerReady: Promise<void> | null = null;
  let timer: ReturnType<typeof setTimeout> | undefined;
  const live = () => !disposed && deps.active.value && deps.enabled.value;
  const domRoot = () => deps.body.value?.querySelector<HTMLElement>(".attachment-preview-text, .attachment-preview-markdown, .inline-block-table") ?? null;
  // The sandboxed document is the one body the host cannot walk: it is searched from inside.
  const htmlRendered = (content: PanelContent | null) =>
    !!content && !deps.raw.value && (content.kind === "html" || (content.kind === "inlineBlock" && content.block.kind === "html"));
  const htmlActive = () => htmlRendered(deps.content.value);
  function activeSource() {
    const kind = deps.content.value?.kind;
    return kind === "text" || (deps.raw.value && (kind === "markdown" || kind === "diff" || kind === "html"))
      ? deps.source?.value : null;
  }
  async function nativeAction(action: string, delta = 0) {
    if (!isMac || deps.index.value === null) return;
    const generation = action === "search" || action === "cancel" ? ++nativeGeneration : nativeToken;
    if (action === "search" || action === "cancel") nativeToken = generation;
    if (action === "search") {
      await ensureNativeListener();
      if (generation !== nativeToken || !live()) return;
    }
    return invoke<void>("popup_preview_find", {
      search: { requestId: deps.requestId.value, index: deps.index.value, generation,
      action, query: query.value, caseSensitive: caseSensitive.value, navigate: pendingNavigation,
      delta: action === "search" ? rememberedCurrent : delta,
      },
    });
  }
  function clearMarks() { if (marked) clearFindMarks(marked); marked = null; }
  function clear() {
    version++; clearTimeout(timer); pendingNavigation = false; htmlAnswered = false; nativeAnswered = false; nativeBusy = false; clearMarks();
    if (deps.content.value?.kind === "native") void nativeAction("cancel").catch(() => {});
    else if (htmlActive()) deps.html.value?.findClear();
    else activeSource()?.findClear();
  }
  function scrollTo(el: HTMLElement) {
    const viewport = deps.body.value;
    if (!viewport) return;
    scrollFindMarkIntoView(el, viewport, 16);
  }
  async function paint(navigate: boolean) {
    const token = version;
    await nextTick();
    if (!live() || token !== version) return;
    if (deps.content.value?.kind === "diff" && !deps.raw.value) {
      const hit = diffMatches.value[state.value.current];
      if (!navigate || !hit || !deps.body.value) return;
      const offset = deps.body.value.querySelector<HTMLElement>(".attachment-diff")?.offsetTop ?? 0;
      deps.body.value.scrollTop = Math.max(0, offset + hit.line * DIFF_ROW_HEIGHT - deps.body.value.clientHeight / 2);
      deps.setTop(deps.body.value.scrollTop);
      await nextTick();
      if (!live() || token !== version) return;
      const line = deps.body.value.querySelector(`[data-find-line="${hit.line}"]`);
      const mark = line?.querySelector<HTMLElement>(".popup-find-hit-current");
      if (mark) scrollTo(mark);
      return;
    }
    clearMarks(); const root = domRoot();
    if (!root || !query.value) return;
    marked = root;
    const marks = applyFindMarks(root, query.value, caseSensitive.value);
    setCurrentFindMark(marks, state.value.current);
    if (navigate && marks[state.value.current]) scrollTo(marks[state.value.current]!);
  }
  function showResult(result: HtmlFindResult) {
    rememberedCurrent = result.current;
    state.value = { total: result.total, current: result.current, status: "ready" };
  }
  // The document answers asynchronously and a newer request makes it answer null; only the latest one lands.
  async function rebuildHtml(token: number) {
    const frame = deps.html.value;
    if (!frame) { htmlAnswered = false; state.value = { total: 0, current: -1, status: "loading" }; return; }
    if (!query.value) {
      frame.findClear();
      htmlAnswered = false;
      pendingNavigation = false;
      rememberedCurrent = -1;
      state.value = { total: 0, current: -1, status: "ready" };
      return;
    }
    // Once the document has answered, the counts stay on show while it works on the next keystroke; before its first
    // answer there is nothing to show, and the bar stays blank instead of announcing the wait.
    if (!htmlAnswered) state.value = { total: 0, current: -1, status: "ready", pending: true };
    let result: HtmlFindResult | null;
    try { result = await frame.find(query.value, caseSensitive.value, pendingNavigation, Math.max(0, rememberedCurrent)); }
    catch { if (token === version && live()) { htmlAnswered = false; state.value = { total: 0, current: -1, status: "error" }; } return; }
    if (!result || token !== version || !live()) return;
    pendingNavigation = false;
    htmlAnswered = true;
    showResult(result);
  }
  async function rebuild(navigate: boolean, reset: boolean, restore = false) {
    const token = ++version;
    clearTimeout(timer);
    if (!live()) return;
    if (reset) rememberedCurrent = 0;
    pendingNavigation ||= navigate;
    if (deps.loading.value || !deps.content.value) { state.value = { total: 0, current: -1, status: "loading" }; return; }
    clearMarks();
    const content = deps.content.value;
    const failure = deps.failed.value ?? (content.kind === "unavailable" ? content.reason : null);
    if (
      failure ||
      content.kind === "image" ||
      (content.kind === "inlineBlock" && content.block.kind === "mermaid" && !deps.raw.value)
    ) {
      state.value = { total: 0, current: -1, status: failure === "readFailed" ? "readFailed" : failure === "limit" ? "limit" : "unsupported" };
      pendingNavigation = false; return;
    }
    if (htmlRendered(content)) { await rebuildHtml(token); return; }
    if (restore) await deps.restoreScroll();
    await nextTick();
    if (token !== version || !live()) return;
    if (content.kind === "native") {
      // The view is working on it: no status is announced, and what its last answer said stays on show.
      nativeBusy = true;
      if (!nativeAnswered) state.value = { total: 0, current: -1, status: "ready", pending: true };
      // Coalesce typing before loading a distinct, cancellable PDF search document.
      timer = setTimeout(async () => {
        if (token !== version || !live()) return;
        try {
          await deps.syncNative();
          if (token !== version || !live()) return;
          await nativeAction("search");
        } catch {
          if (token === version && live()) { nativeBusy = false; nativeAnswered = true; state.value = { total: 0, current: -1, status: "error" }; }
        }
      }, 100);
      return;
    }
    const source = activeSource();
    if (source) {
      diffMatches.value = [];
      showResult(source.find(query.value, caseSensitive.value, pendingNavigation, rememberedCurrent));
      if (pendingNavigation && deps.body.value) deps.setTop(deps.body.value.scrollTop);
      pendingNavigation = false;
      return;
    }
    const old = diffMatches.value[state.value.current];
    let total = 0;
    if (content.kind === "diff" && !deps.raw.value) {
      diffMatches.value = diffFindMatches(content.parsed, query.value, caseSensitive.value);
      total = diffMatches.value.length;
    } else { diffMatches.value = []; total = domRoot() ? findHighlightableRanges(domRoot()!, query.value, caseSensitive.value).length : 0; }
    let current = reset ? 0 : rememberedCurrent;
    if (!reset && old && diffMatches.value.length) {
      const same = diffMatches.value.findIndex(m => m.line === old.line && m.start === old.start);
      if (same >= 0) current = same;
    }
    state.value = { total, current: total ? Math.max(0, Math.min(current, total - 1)) : -1, status: "ready" };
    rememberedCurrent = state.value.current;
    const move = pendingNavigation; pendingNavigation = false;
    await paint(move);
  }
  const adapter: AttachmentFindAdapter = {
    state,
    search(value, sensitive, navigate, reset = true) {
      query.value = value; caseSensitive.value = sensitive;
      void rebuild(navigate, reset);
    },
    async go(delta) {
      if (!live() || state.value.status !== "ready" || !state.value.total) return;
      if (deps.content.value?.kind === "native") {
        // A search under way is rewriting the hits that stepping would walk.
        if (nativeBusy) return;
        await nativeAction("go", delta).catch(() => { state.value.status = "error"; });
        return;
      }
      if (htmlActive()) {
        const result = await deps.html.value?.findGo(delta);
        if (result && live()) showResult(result);
        return;
      }
      const source = activeSource();
      if (source) {
        showResult(source.findGo(delta));
        if (deps.body.value) deps.setTop(deps.body.value.scrollTop);
        return;
      }
      state.value.current = (state.value.current + delta + state.value.total) % state.value.total;
      rememberedCurrent = state.value.current;
      await paint(true);
    },
    refresh() { void rebuild(false, false); },
    clear,
    selection() {
      if (htmlActive()) return deps.html.value?.findSelection() ?? "";
      const source = activeSource();
      if (source) return source.findSelection();
      const selection = window.getSelection();
      const root = deps.body.value;
      return root && selection?.anchorNode && root.contains(selection.anchorNode) && selection.focusNode && root.contains(selection.focusNode)
        ? selection.toString().trim() : nativeSelection;
    },
    restoreFocus() {
      if (deps.content.value?.kind === "native") void nativeAction("focus").catch(() => {});
      else if (htmlActive()) deps.html.value?.focusFrame();
      else deps.body.value?.focus({ preventScroll: true });
    },
  };
  watch([deps.index, deps.content, deps.raw, deps.loading, deps.failed, deps.html, () => deps.source?.value ?? null], (values, old) => {
    if (!live()) return;
    const changedFile = values[0] !== old[0] || (values[1]?.kind === "inlineBlock" && values[1] !== old[1]);
    nativeSelection = "";
    // What another file answered says nothing about this one.
    if (changedFile) { htmlAnswered = false; nativeAnswered = false; }
    void rebuild(changedFile, changedFile, values[1]?.kind !== "inlineBlock");
  }, { flush: "post" });
  watch(deps.active, active => { if (!active) clear(); }, { flush: "sync" });
  function ensureNativeListener(): Promise<void> {
    if (listenerReady) return listenerReady;
    listenerReady = listen<Omit<AttachmentFindState, "status"> & {
      requestId: string; index: number; generation: number; selection?: string;
      // The native view also reports that it is working: the file is still loading, or its search is under way.
      status: AttachmentFindStatus | "searching";
    }>("popup-preview-find", event => {
    const result = event.payload;
    if (!live() || result.requestId !== deps.requestId.value || result.index !== deps.index.value || result.generation !== nativeToken) return;
    if (result.status === "loading" || result.status === "searching") {
      if (!nativeAnswered) state.value = { total: 0, current: -1, status: "ready", pending: true };
      return;
    }
    nativeBusy = false; nativeAnswered = true;
    state.value = { total: result.total, current: result.current, status: result.status };
    if (result.status === "ready" || result.status === "noText") rememberedCurrent = result.current;
    nativeSelection = result.selection ?? "";
    pendingNavigation = false;
    }).then(off => { if (disposed) off(); else unlisten = off; });
    return listenerReady;
  }
  onBeforeUnmount(() => { clear(); disposed = true; unlisten?.(); });
  return { adapter, diffQuery: computed(() => deps.enabled.value ? query.value : ""), diffCaseSensitive: caseSensitive,
    diffCurrent: computed(() => deps.enabled.value ? diffMatches.value[state.value.current] ?? null : null) };
}
