<script setup lang="ts">
// Inline session history thread rendered directly above the current active request inside `.content`:
// manages topbar actions (load older with scrollHeight anchoring, expand/collapse long messages,
// open independent History window, collapse), the "Current request" divider, read-only floating
// annotation popovers / jump lists, and tracking whether the user is scrolled far above current.
import { computed, nextTick, onBeforeUnmount, onMounted, ref, watch } from "vue";
import { useI18n } from "vue-i18n";
import { widenLocaleToFull } from "../../i18n";
import { noteReplyOf } from "../../lib/history";
import { formatTextLocation, targetLabel } from "../../lib/attachmentAnnotations";
import { summarizeHtmlEntry } from "../../lib/htmlAnnotations";
import type { AttachmentAnnotationGroup, RemoteAttachmentRef } from "../../lib/types";
import SessionHistoryTurn from "./SessionHistoryTurn.vue";
import type { PopupSessionHistory, SessionHistoryTurn as TurnData } from "./usePopupSessionHistory";

const props = defineProps<{
  history: PopupSessionHistory;
  requestId: string;
  contentEl: HTMLElement | null;
  currentCreatedAtMs?: number;
  agentKind?: string | null;
  agentLabel?: string;
  sourceName?: string;
  openHistoryWindow?: () => void;
}>();

const emit = defineEmits<{
  "far-above-change": [farAbove: boolean];
}>();

const { t, te, locale } = useI18n();
const localeRevision = ref(0);
const widenSettled = ref(false);
const catalogReady = computed(() => {
  void localeRevision.value;
  void locale.value;
  return te("history.copy") && te("history.note") && te("history.channel.popup");
});
const threadEl = ref<HTMLElement | null>(null);
const dividerEl = ref<HTMLElement | null>(null);
const turnRefs = new Map<string, InstanceType<typeof SessionHistoryTurn>>();

function setTurnRef(id: string, instance: unknown) {
  if (instance) turnRefs.set(id, instance as InstanceType<typeof SessionHistoryTurn>);
  else turnRefs.delete(id);
}

// ===== Floating Read-Only Annotation Popover (Detail or Jump List) =====
interface PopoverDetail {
  mode: "detail";
  turnId: string;
  number: number;
  timeText: string;
  quote: string;
  note: string;
}
interface JumpListItem {
  key: string;
  number: number;
  isAttachment: boolean;
  header: string;
  note: string;
  run: () => void;
}
interface PopoverList {
  mode: "list";
  turnId: string;
  items: JumpListItem[];
  remoteMessageNoteCount: number;
}
type ActivePopover = (PopoverDetail | PopoverList) & { left: number; top: number };

const popover = ref<ActivePopover | null>(null);
const popoverEl = ref<HTMLElement | null>(null);

function closePopover() {
  popover.value = null;
}

function turnIsAgentOnly(turn: TurnData): boolean {
  if (turn.kind === "local") {
    const e = turn.entry;
    const noteCount =
      (e.annotations?.length ?? 0) +
      (e.attachmentAnnotations?.length ?? e.draft?.attachmentAnnotations?.length ?? 0);
    if (e.async) {
      const reply = noteReplyOf(e);
      const hasReply = Boolean(reply?.text.trim() || (reply?.attachments?.length ?? 0) > 0);
      return !hasReply && noteCount === 0;
    }
    return e.questions.length === 0 && noteCount === 0;
  }
  const ex = turn.exchange;
  const noteCount =
    (ex.notes ?? 0) + (ex.noteReply?.notes ?? 0) + (ex.attachmentAnnotations?.length ?? 0);
  if (ex.async) {
    const r = ex.noteReply;
    const hasReply = Boolean(r?.text.trim() || (r?.attachments ?? 0) > 0);
    return !hasReply && noteCount === 0;
  }
  return ex.qs.length === 0 && noteCount === 0;
}

function askTimeOf(turn: TurnData): number | null {
  const raw = turn.kind === "local" ? turn.entry.askedAtMs : turn.exchange.askedAt;
  return raw != null && Number.isFinite(raw) && raw > 0 ? raw : null;
}

function formatElapsedLabel(deltaMs: number): string | null {
  if (!Number.isFinite(deltaMs) || deltaMs <= 0) return null;
  const sec = Math.max(1, Math.round(deltaMs / 1000));
  if (sec < 60) return t("popup.sessionHistory.elapsedSeconds", { n: sec });
  const min = Math.round(sec / 60);
  if (min < 60) return t("popup.sessionHistory.elapsedMinutes", { n: min });
  const hours = Math.floor(min / 60);
  const remMin = min % 60;
  if (hours < 24) {
    return remMin > 0
      ? t("popup.sessionHistory.elapsedHoursMinutes", { h: hours, m: remMin })
      : t("popup.sessionHistory.elapsedHours", { h: hours });
  }
  const days = Math.floor(hours / 24);
  return t("popup.sessionHistory.elapsedDays", { n: days });
}

function elapsedAfterTurn(index: number): string | null {
  const list = props.history.turns.value;
  if (index < 0 || index >= list.length - 1) return null;
  const prev = list[index];
  const next = list[index + 1];
  // Consecutive Agent-only notes stay tightly grouped with no elapsed label between them.
  if (turnIsAgentOnly(prev)) return null;
  const nextStart = askTimeOf(next) ?? next.at;
  return formatElapsedLabel(nextStart - prev.at);
}

const elapsedBeforeCurrent = computed<string | null>(() => {
  const list = props.history.turns.value;
  const curMs = props.currentCreatedAtMs;
  if (!list.length || !curMs || !Number.isFinite(curMs) || curMs <= 0) return null;
  const newest = list[list.length - 1];
  const refMs = turnIsAgentOnly(newest) ? (askTimeOf(newest) ?? newest.at) : newest.at;
  return formatElapsedLabel(curMs - refMs);
});

let widenSeq = 0;
watch(
  () => [props.history.open.value, locale.value] as const,
  ([isOpen, lang]) => {
    if (!isOpen) return;
    if (catalogReady.value) {
      widenSettled.value = true;
      return;
    }
    widenSettled.value = false;
    const seq = ++widenSeq;
    // Popup routes boot with the slim "popup" locale chunk; widen when inline history opens so
    // history.copy / history.channel.* / history.note always resolve to localized copy.
    void widenLocaleToFull(lang === "zh" ? "zh" : "en")
      .catch(() => {})
      .finally(() => {
        if (seq !== widenSeq) return;
        localeRevision.value++;
        widenSettled.value = true;
      });
  },
  { immediate: true },
);

function formatTime(ms: number): string {
  if (!Number.isFinite(ms) || ms <= 0) return "";
  const d = new Date(ms);
  const pad = (n: number) => String(n).padStart(2, "0");
  return `${pad(d.getHours())}:${pad(d.getMinutes())}`;
}

function computePopoverPosition(rect: DOMRect, estimatedHeight = 160): { left: number; top: number } {
  const popW = 320;
  const vw = window.innerWidth || 800;
  const vh = window.innerHeight || 600;
  const left = Math.max(12, Math.min(vw - popW - 12, rect.left + rect.width / 2 - popW / 2));
  let top = rect.bottom + 8;
  if (top + estimatedHeight > vh - 16) {
    top = Math.max(12, rect.top - estimatedHeight - 8);
  }
  return { left, top };
}

function findTurn(turnId: string): TurnData | undefined {
  return props.history.turns.value.find((item) => item.id === turnId);
}

function onClickMark(payload: { turnId: string; noteIndex: number; rect: DOMRect }) {
  const turn = findTurn(payload.turnId);
  if (!turn || turn.kind !== "local") return;
  const note = (turn.entry.annotations ?? [])[payload.noteIndex];
  if (!note) return;
  const pos = computePopoverPosition(payload.rect, 150);
  popover.value = {
    mode: "detail",
    turnId: turn.id,
    number: payload.noteIndex + 1,
    timeText: formatTime(turn.at),
    quote: note.quote,
    note: note.note,
    ...pos,
  };
}

function findRemoteAssetById(
  exchange: Extract<TurnData, { kind: "remote" }>["exchange"],
  assetId: string,
): RemoteAttachmentRef | null {
  for (const pic of exchange.pictures ?? []) {
    if (pic.assetId === assetId) return pic;
  }
  for (const q of exchange.qs) {
    for (const pic of q.pictures ?? []) {
      if (pic.assetId === assetId) return pic;
    }
  }
  for (const inline of exchange.inlineAssets ?? []) {
    if (inline.asset?.assetId === assetId) return inline.asset;
  }
  return null;
}

function jumpToLocalMessageNote(turnId: string, noteIndex: number) {
  closePopover();
  const turn = findTurn(turnId);
  if (!turn || turn.kind !== "local") return;
  const note = (turn.entry.annotations ?? [])[noteIndex];
  if (!note) return;
  props.history.setTurnExpanded(turnId, true);
  void nextTick(() => {
    const comp = turnRefs.get(turnId);
    const rect = comp?.locateMessageAnnotation(noteIndex);
    if (!rect) return;
    const pos = computePopoverPosition(rect, 150);
    popover.value = {
      mode: "detail",
      turnId,
      number: noteIndex + 1,
      timeText: formatTime(turn.at),
      quote: note.quote,
      note: note.note,
      ...pos,
    };
  });
}

function buildLocalJumpItems(turn: Extract<TurnData, { kind: "local" }>): JumpListItem[] {
  const items: JumpListItem[] = [];
  const entry = turn.entry;
  (entry.annotations ?? []).forEach((ann, idx) => {
    items.push({
      key: `m-${idx}`,
      number: idx + 1,
      isAttachment: false,
      header: ann.quote,
      note: ann.note,
      run: () => jumpToLocalMessageNote(turn.id, idx),
    });
  });

  const groups: AttachmentAnnotationGroup[] = entry.attachmentAnnotations?.length
    ? entry.attachmentAnnotations
    : (entry.draft?.attachmentAnnotations ?? []);
  groups.forEach((group, gi) => {
    const label = targetLabel(group.target);
    if (group.kind === "text") {
      group.entries.forEach((e, ei) => {
        const loc = formatTextLocation(e);
        items.push({
          key: `att-t-${gi}-${ei}`,
          number: ei + 1,
          isAttachment: true,
          header: loc ? `${label} · ${loc}` : label,
          note: e.note || e.quote,
          run: () => {
            closePopover();
            turnRefs.get(turn.id)?.openAnnotationTarget(group.target);
          },
        });
      });
    } else if (group.kind === "image") {
      group.marks.forEach((mark) => {
        items.push({
          key: `att-i-${gi}-${mark.number}`,
          number: mark.number,
          isAttachment: true,
          header: `${label} · ${t(`popup.imageAnnotate.kind.${mark.geometry.kind}`)}`,
          note: mark.note || t("popup.imageAnnotate.noNote"),
          run: () => {
            closePopover();
            turnRefs.get(turn.id)?.openAnnotationTarget(group.target);
          },
        });
      });
    } else {
      group.entries.forEach((e) => {
        items.push({
          key: `att-h-${gi}-${e.number}`,
          number: e.number,
          isAttachment: true,
          header: `${label} · ${summarizeHtmlEntry(e).title}`,
          note: e.note || t("popup.htmlAnnotate.noNote"),
          run: () => {
            closePopover();
            turnRefs.get(turn.id)?.openAnnotationTarget(group.target);
          },
        });
      });
    }
  });
  return items;
}

function buildRemoteJumpItems(turn: Extract<TurnData, { kind: "remote" }>): JumpListItem[] {
  const items: JumpListItem[] = [];
  const ex = turn.exchange;
  (ex.attachmentAnnotations ?? []).forEach((ann, ai) => {
    const openTarget = () => {
      closePopover();
      if (ann.pictureId) {
        const asset = findRemoteAssetById(ex, ann.pictureId);
        if (asset) props.history.openRemoteAsset(ex, asset);
      }
    };
    if (ann.kind === "image") {
      (ann.marks ?? []).forEach((mark) => {
        items.push({
          key: `ri-${ai}-${mark.number}`,
          number: mark.number,
          isAttachment: true,
          header: `${ann.name} · ${t(`popup.imageAnnotate.kind.${mark.geometry.kind}`)}`,
          note: mark.note || t("popup.imageAnnotate.noNote"),
          run: openTarget,
        });
      });
    } else if (ann.kind === "text") {
      (ann.entries ?? []).forEach((e, ei) => {
        items.push({
          key: `rt-${ai}-${ei}`,
          number: ei + 1,
          isAttachment: true,
          header: e.location ? `${ann.name} · ${e.location}` : ann.name,
          note: e.note || e.quote,
          run: openTarget,
        });
      });
    } else if (ann.kind === "html") {
      (ann.htmlEntries ?? []).forEach((e) => {
        items.push({
          key: `rh-${ai}-${e.number}`,
          number: e.number,
          isAttachment: true,
          header: `${ann.name} · ${summarizeHtmlEntry(e).title}`,
          note: e.note || t("popup.htmlAnnotate.noNote"),
          run: openTarget,
        });
      });
    }
  });
  return items;
}

function onOpenAnnotations(payload: { turnId: string; rect: DOMRect }) {
  if (popover.value?.mode === "list" && popover.value.turnId === payload.turnId) {
    closePopover();
    return;
  }
  const turn = findTurn(payload.turnId);
  if (!turn) return;
  const items = turn.kind === "local" ? buildLocalJumpItems(turn) : buildRemoteJumpItems(turn);
  const remoteMessageNoteCount =
    turn.kind === "remote" ? (turn.exchange.notes ?? 0) + (turn.exchange.noteReply?.notes ?? 0) : 0;
  const pos = computePopoverPosition(payload.rect, Math.min(280, 64 + items.length * 50));
  popover.value = {
    mode: "list",
    turnId: turn.id,
    items,
    remoteMessageNoteCount,
    ...pos,
  };
}

// ===== Scroll Anchoring, Subtle Peek & Scroll Restoration =====
let openFrameToken = 0;
const savedScrollByRequest = new Map<string, number>();
const framedRequests = new Set<string>();

interface OpenPin {
  reqId: string;
  token: number;
  anchorEl: HTMLElement | null;
  anchorViewportY: number;
  hasLayoutRect: boolean;
  savedScrollTop: number;
}
let activePin: OpenPin | null = null;
let pinResizeObserver: ResizeObserver | null = null;
let turnResizeObserver: ResizeObserver | null = null;
let runwayResizeObserver: ResizeObserver | null = null;
let runwayMutationObserver: MutationObserver | null = null;
let appliedRunwayScroller: HTMLElement | null = null;
let appliedRunwayPx = 0;
const lastTurnHeights = new WeakMap<Element, number>();
let lastDividerViewportY: number | null = null;
let recentTurnClickUntil = 0;
let preOpenAnchorByRequest = new Map<string, { viewportY: number; scrollTop: number }>();

function stopPinObserver() {
  pinResizeObserver?.disconnect();
  pinResizeObserver = null;
  activePin = null;
}

function stopTurnResizeObserver() {
  turnResizeObserver?.disconnect();
  turnResizeObserver = null;
  lastDividerViewportY = null;
}

function clearBottomRunway(target?: HTMLElement | null) {
  const el = target ?? appliedRunwayScroller ?? props.contentEl;
  if (el) {
    el.removeAttribute("data-sh-runway");
    el.style.removeProperty("--sh-bottom-runway");
  }
  if (!target || target === appliedRunwayScroller) {
    appliedRunwayScroller = null;
    appliedRunwayPx = 0;
  }
}

function stopRunwayObservers() {
  runwayResizeObserver?.disconnect();
  runwayResizeObserver = null;
  runwayMutationObserver?.disconnect();
  runwayMutationObserver = null;
}

function snapshotDividerViewportY() {
  const scroller = props.contentEl;
  const divider = dividerEl.value;
  if (!scroller || !divider || !props.history.open.value) {
    lastDividerViewportY = null;
    return;
  }
  const scrollerRect = scroller.getBoundingClientRect();
  const dividerRect = divider.getBoundingClientRect();
  if (scrollerRect.height > 0 || dividerRect.height > 0) {
    lastDividerViewportY = dividerRect.top - scrollerRect.top;
  }
}

function readingInsetsOf(scroller: HTMLElement): { start: number; end: number } {
  const style = getComputedStyle(scroller);
  const start = parseFloat(style.scrollPaddingTop) || parseFloat(style.paddingTop) || 0;
  const end = parseFloat(style.scrollPaddingBottom) || 0;
  return { start, end };
}

function offsetInScroller(scroller: HTMLElement, el: HTMLElement): number {
  const scrollerRect = scroller.getBoundingClientRect();
  const elRect = el.getBoundingClientRect();
  if (scrollerRect.height > 0 || elRect.height > 0) {
    return elRect.top - scrollerRect.top + scroller.scrollTop;
  }
  return el.offsetTop;
}

function isFlowContentChild(el: Element): el is HTMLElement {
  if (!(el instanceof HTMLElement)) return false;
  if (el.hasAttribute("data-session-history-thread")) return false;
  if (el.classList.contains("question-skip")) return false;
  const pos = getComputedStyle(el).position;
  if (pos === "absolute" || pos === "fixed") return false;
  return el.getBoundingClientRect().height > 0 || el.offsetHeight > 0;
}

function currentFlowChildren(scroller: HTMLElement): HTMLElement[] {
  const out: HTMLElement[] = [];
  for (const child of Array.from(scroller.children)) {
    if (isFlowContentChild(child)) out.push(child);
  }
  return out;
}

function findCurrentContentAnchor(scroller: HTMLElement): HTMLElement | null {
  for (const child of Array.from(scroller.children)) {
    if (isFlowContentChild(child)) return child;
  }
  return null;
}

/**
 * Measure the extra bottom runway needed while inline session history is open on a short active
 * request so `repinCurrentRequest()` is never clamped by `scrollHeight - clientHeight` and the
 * smooth reveal glide matches long requests across all content and history heights.
 */
function computeBottomRunwayPx(scroller: HTMLElement): number {
  const thread = threadEl.value;
  if (!thread || !props.history.open.value || props.history.turns.value.length === 0) return 0;
  const scrollerRect = scroller.getBoundingClientRect();
  if (scrollerRect.height <= 0 || scroller.clientHeight <= 0) return 0;
  const flowChildren = currentFlowChildren(scroller);
  if (!flowChildren.length) return 0;

  const firstEl = flowChildren[0];
  const firstRect = firstEl.getBoundingClientRect();
  const firstStyle = getComputedStyle(firstEl);
  const firstTop = firstRect.top - scrollerRect.top + scroller.scrollTop;
  const firstMarginTop = parseFloat(firstStyle.marginTop) || 0;

  let contentBottom = firstTop;
  for (const child of flowChildren) {
    const rect = child.getBoundingClientRect();
    const mb = parseFloat(getComputedStyle(child).marginBottom) || 0;
    const bottom = rect.bottom - scrollerRect.top + scroller.scrollTop + mb;
    if (bottom > contentBottom) contentBottom = bottom;
  }

  const basePaddingBottom = parseFloat(getComputedStyle(scroller).paddingBottom) || 0;
  const naturalCurrentSpan = Math.max(0, contentBottom - firstTop) + basePaddingBottom;

  const threadRect = thread.getBoundingClientRect();
  const hasThreadBox = threadRect.height > 0 || thread.offsetHeight > 0;
  const preOpen = preOpenAnchorByRequest.get(props.requestId);
  const restingViewportY = hasThreadBox
    ? Math.max(0, offsetInScroller(scroller, thread) + firstMarginTop)
    : preOpen && preOpen.scrollTop <= 0.5
      ? Math.max(0, preOpen.viewportY)
      : Math.max(0, readingInsetsOf(scroller).start + firstMarginTop);

  const requiredSpan = Math.max(0, scroller.clientHeight - restingViewportY);
  return Math.max(0, Math.ceil(requiredSpan - naturalCurrentSpan));
}

function applyBottomRunway(scroller: HTMLElement, nextPx: number) {
  if (appliedRunwayScroller && appliedRunwayScroller !== scroller) {
    clearBottomRunway(appliedRunwayScroller);
  }
  const rounded = Math.max(0, Math.round(nextPx));
  if (rounded <= 0) {
    clearBottomRunway(scroller);
    return;
  }
  if (appliedRunwayScroller === scroller && Math.abs(appliedRunwayPx - rounded) < 1) {
    return;
  }
  scroller.setAttribute("data-sh-runway", "");
  scroller.style.setProperty("--sh-bottom-runway", `${rounded}px`);
  appliedRunwayScroller = scroller;
  appliedRunwayPx = rounded;
}

function syncBottomRunway() {
  const scroller = props.contentEl;
  if (!scroller || !props.history.open.value || props.history.turns.value.length === 0) {
    clearBottomRunway();
    return;
  }
  applyBottomRunway(scroller, computeBottomRunwayPx(scroller));
}

function startRunwayObservers() {
  stopRunwayObservers();
  const scroller = props.contentEl;
  if (!scroller || !props.history.open.value || props.history.turns.value.length === 0) return;

  const observeTargets = () => {
    if (!runwayResizeObserver) return;
    runwayResizeObserver.disconnect();
    try {
      runwayResizeObserver.observe(scroller, { box: "border-box" });
    } catch {
      runwayResizeObserver.observe(scroller);
    }
    for (const child of currentFlowChildren(scroller)) {
      runwayResizeObserver.observe(child);
    }
  };

  if (typeof ResizeObserver !== "undefined") {
    runwayResizeObserver = new ResizeObserver(() => {
      syncBottomRunway();
      if (activePin) repinCurrentRequest();
      updateFarAbove();
    });
    observeTargets();
  }

  if (typeof MutationObserver !== "undefined") {
    runwayMutationObserver = new MutationObserver(() => {
      observeTargets();
      syncBottomRunway();
      if (activePin) repinCurrentRequest();
      updateFarAbove();
    });
    runwayMutationObserver.observe(scroller, { childList: true });
  }
}

function nextVisibleSibling(el: HTMLElement): HTMLElement | null {
  let cur = el.nextElementSibling;
  while (cur) {
    if (isFlowContentChild(cur)) return cur;
    cur = cur.nextElementSibling;
  }
  return null;
}

function captureAnchorPin(
  reqId: string,
  token: number,
  scroller: HTMLElement | null,
  overridePreOpen?: { viewportY: number; scrollTop: number },
): OpenPin {
  const savedScrollTop = overridePreOpen?.scrollTop ?? (scroller ? scroller.scrollTop : 0);
  const anchorEl = scroller ? findCurrentContentAnchor(scroller) : null;
  const scrollerRect = scroller?.getBoundingClientRect();
  const elRect = anchorEl?.getBoundingClientRect();
  const hasLayoutRect = Boolean(
    anchorEl && scrollerRect && elRect && (scrollerRect.height > 0 || elRect.height > 0),
  );
  const measuredY = hasLayoutRect && scrollerRect && elRect ? elRect.top - scrollerRect.top : 0;
  const anchorViewportY =
    overridePreOpen && hasLayoutRect ? overridePreOpen.viewportY : measuredY;
  return {
    reqId,
    token,
    anchorEl,
    anchorViewportY,
    hasLayoutRect,
    savedScrollTop,
  };
}

function threadSpanInScroller(scroller: HTMLElement): number {
  const thread = threadEl.value;
  if (!thread) return 0;
  const next = nextVisibleSibling(thread);
  if (next) {
    const span = offsetInScroller(scroller, next) - offsetInScroller(scroller, thread);
    if (span > 0) return span;
  }
  const rectHeight = thread.getBoundingClientRect().height;
  if (rectHeight > 0) return rectHeight;
  if (thread.offsetHeight > 0) return thread.offsetHeight;
  const divider = dividerEl.value;
  return divider ? offsetInScroller(scroller, divider) + (divider.offsetHeight || 0) : 0;
}

function computePeekTarget(scroller: HTMLElement, divider: HTMLElement): number {
  const { start: topInset, end: bottomInset } = readingInsetsOf(scroller);
  const visibleHeight = Math.max(120, scroller.clientHeight - topInset - bottomInset);
  // Show a modest sliver (~44-68px of the newest turn above the 64px breathing gap + divider)
  // so the user immediately sees history is ready above while keeping most of the active request visible.
  const idealPeek = Math.min(132, Math.max(108, Math.round(visibleHeight * 0.22)));
  const peekAboveDivider = Math.min(idealPeek, Math.round(visibleHeight * 0.38));
  const dividerTop = offsetInScroller(scroller, divider);
  return Math.max(0, dividerTop - topInset - peekAboveDivider);
}

/**
 * Keep the current request's anchor element at its exact pre-open viewport coordinate while
 * `.sh-thread` mounts, folds long turns, or enhances Markdown blocks (WebKit lacks CSS
 * `overflow-anchor`, so any uncompensated height change above the viewport shifts the page).
 */
function repinCurrentRequest(): boolean {
  const pin = activePin;
  if (!pin || pin.token !== openFrameToken || !props.history.open.value || props.requestId !== pin.reqId) {
    return false;
  }
  const scroller = props.contentEl;
  if (!scroller) return false;
  if (pin.hasLayoutRect && pin.anchorEl && pin.anchorEl.isConnected) {
    const scrollerRect = scroller.getBoundingClientRect();
    const elRect = pin.anchorEl.getBoundingClientRect();
    if (scrollerRect.height > 0 || elRect.height > 0) {
      const currentY = elRect.top - scrollerRect.top;
      const drift = currentY - pin.anchorViewportY;
      if (Math.abs(drift) > 0.5) {
        const max = Math.max(0, scroller.scrollHeight - scroller.clientHeight);
        scroller.scrollTop = Math.max(0, Math.min(max, scroller.scrollTop + drift));
      }
      return true;
    }
  }
  // Fallback when DOM bounding rects are zero (e.g. JSDOM unit tests).
  const span = threadSpanInScroller(scroller);
  if (span > 0) {
    scroller.scrollTop = Math.max(0, pin.savedScrollTop + span);
    return true;
  }
  return false;
}

function startPinObserver() {
  pinResizeObserver?.disconnect();
  pinResizeObserver = null;
  const thread = threadEl.value;
  if (!thread || !activePin || typeof ResizeObserver === "undefined") return;
  pinResizeObserver = new ResizeObserver(() => {
    repinCurrentRequest();
  });
  pinResizeObserver.observe(thread);
}

/**
 * Compensate for async off-screen turn resizes (Mermaid, HTML sandbox height, image decode, wide
 * tables) ONLY for the uncompensated portion of viewport drift, so we neither drift on engines
 * without CSS `overflow-anchor` nor double-shift when WebKit's native scroll anchoring already
 * compensated the height change. Explicit clicks inside turns are exempt so expanding flows down.
 */
function syncTurnResizeObserver() {
  stopTurnResizeObserver();
  const thread = threadEl.value;
  if (!thread || !props.history.open.value || typeof ResizeObserver === "undefined") return;
  const turnNodes = Array.from(thread.querySelectorAll<HTMLElement>("[data-sh-turn]"));
  if (!turnNodes.length) return;
  for (const el of turnNodes) {
    const h = el.getBoundingClientRect().height;
    if (h > 0) lastTurnHeights.set(el, h);
  }
  snapshotDividerViewportY();
  turnResizeObserver = new ResizeObserver((entries) => {
    const scroller = props.contentEl;
    if (!scroller || !props.history.open.value) return;
    if (activePin) {
      for (const entry of entries) {
        const h = entry.target.getBoundingClientRect().height;
        if (h > 0) lastTurnHeights.set(entry.target, h);
      }
      repinCurrentRequest();
      snapshotDividerViewportY();
      return;
    }
    const skipCompensate = Date.now() < recentTurnClickUntil;
    const scrollerRect = scroller.getBoundingClientRect();
    const { start: topInset } = readingInsetsOf(scroller);
    let totalDelta = 0;
    for (const entry of entries) {
      const el = entry.target as HTMLElement;
      const nextH = el.getBoundingClientRect().height;
      const prevH = lastTurnHeights.get(el);
      lastTurnHeights.set(el, nextH);
      if (skipCompensate || prevH === undefined || prevH <= 0) continue;
      const delta = nextH - prevH;
      if (Math.abs(delta) < 0.5) continue;
      const elRect = el.getBoundingClientRect();
      // Only compensate turns whose top edge is already scrolled above the reading line.
      if (elRect.top < scrollerRect.top + topInset - 4) {
        totalDelta += delta;
      }
    }
    const divider = dividerEl.value;
    if (Math.abs(totalDelta) >= 0.5 && scroller.scrollTop > 0 && divider && lastDividerViewportY !== null) {
      const actualDividerY = divider.getBoundingClientRect().top - scrollerRect.top;
      const drift = actualDividerY - lastDividerViewportY;
      // Compensate only what the browser did not already absorb via native scroll anchoring.
      const correction =
        totalDelta > 0
          ? Math.max(0, Math.min(totalDelta, drift))
          : Math.min(0, Math.max(totalDelta, drift));
      if (Math.abs(correction) >= 0.5) {
        const max = Math.max(0, scroller.scrollHeight - scroller.clientHeight);
        scroller.scrollTop = Math.max(0, Math.min(max, scroller.scrollTop + correction));
        updateFarAbove();
      }
    }
    snapshotDividerViewportY();
  });
  for (const el of turnNodes) turnResizeObserver.observe(el);
}

function onThreadPointerDown(event: MouseEvent) {
  const target = event.target as Element | null;
  if (target?.closest("[data-sh-turn] button, [data-sh-turn] .sh-msg-wrap.is-clipped")) {
    recentTurnClickUntil = Date.now() + 450;
  }
}

async function handleLoadOlder() {
  openFrameToken++;
  stopPinObserver();
  closePopover();
  const scroller = props.contentEl;
  const prevHeight = scroller?.scrollHeight ?? 0;
  const prevTop = scroller?.scrollTop ?? 0;
  const added = await props.history.loadOlder();
  if (added > 0 && scroller) {
    await nextTick();
    const delta = scroller.scrollHeight - prevHeight;
    if (delta > 0) scroller.scrollTop = prevTop + delta;
    syncTurnResizeObserver();
  }
  updateFarAbove();
}

function scrollToCurrent(smooth = true) {
  openFrameToken++;
  stopPinObserver();
  closePopover();
  const scroller = props.contentEl;
  const divider = dividerEl.value;
  if (!scroller) return;
  if (divider) {
    const { start: topInset } = readingInsetsOf(scroller);
    const target = Math.max(0, offsetInScroller(scroller, divider) - topInset - 12);
    scroller.scrollTo({ top: target, behavior: smooth ? "smooth" : "auto" });
  } else {
    scroller.scrollTo({ top: 0, behavior: smooth ? "smooth" : "auto" });
  }
}

async function scheduleInitialReveal(reqId: string, token: number) {
  // 1. Reserve any needed bottom scroll runway first so pinning is never clamped on short bodies,
  //    then hold the current request completely still through mount + child onMounted() folding ticks.
  syncBottomRunway();
  startRunwayObservers();
  startPinObserver();
  syncTurnResizeObserver();
  repinCurrentRequest();
  await nextTick();
  if (token !== openFrameToken || !props.history.open.value || props.requestId !== reqId) return;
  syncBottomRunway();
  syncTurnResizeObserver();
  repinCurrentRequest();
  await nextTick();
  if (token !== openFrameToken || !props.history.open.value || props.requestId !== reqId) return;
  syncBottomRunway();
  repinCurrentRequest();
  framedRequests.add(reqId);
  updateFarAbove();

  // 2. Frame 1: repin right before paint so WebKit's compositor commits the exact anchored
  //    scrollTop with 0px jump or flash.
  requestAnimationFrame(() => {
    if (token !== openFrameToken || !props.history.open.value || props.requestId !== reqId) return;
    syncBottomRunway();
    repinCurrentRequest();
    // 3. Frame 2: compositor now owns the anchored scrollTop; hand off to the off-screen turn
    //    ResizeObserver and gently glide upward to reveal the divider + bottom edge of the newest
    //    historical turn (even when opened while scrolled down; closing restores pre-open scrollTop).
    requestAnimationFrame(() => {
      if (token !== openFrameToken || !props.history.open.value || props.requestId !== reqId) return;
      stopPinObserver();
      syncBottomRunway();
      syncTurnResizeObserver();
      const scroller = props.contentEl;
      const divider = dividerEl.value;
      if (!scroller || !divider) return;
      const target = computePeekTarget(scroller, divider);
      if (target < scroller.scrollTop - 1) {
        scroller.scrollTo({ top: target, behavior: "smooth" });
      }
      updateFarAbove();
    });
  });
}

const farAbove = ref(false);
function updateFarAbove() {
  const scroller = props.contentEl;
  const divider = dividerEl.value;
  if (!props.history.open.value || props.history.turns.value.length === 0 || !scroller || !divider) {
    if (farAbove.value) {
      farAbove.value = false;
      emit("far-above-change", false);
    }
    return;
  }
  const viewBottom = scroller.scrollTop + scroller.clientHeight;
  const next = offsetInScroller(scroller, divider) > viewBottom - 80;
  if (next !== farAbove.value) {
    farAbove.value = next;
    emit("far-above-change", next);
  }
}

let pendingInitialFrame = false;
let pendingCloseRestore: { reqId: string; token: number; top: number } | null = null;

// Capture pre-DOM-change scroll geometry and anchor element synchronously before Vue mutates DOM,
// covering BOTH immediate open (`open: false -> true`) AND async turn arrival (`turns: 0 -> N`
// from slow remote Mac fetches, post-wheel arrivals, or clicking Retry after an error).
watch(
  () => [props.requestId, props.history.open.value, props.history.turns.value.length] as const,
  ([reqId, isOpen, count], [prevReqId, prevOpen, prevCount]) => {
    closePopover();
    if (reqId !== prevReqId) {
      openFrameToken++;
      stopPinObserver();
      stopTurnResizeObserver();
      stopRunwayObservers();
      clearBottomRunway();
      pendingInitialFrame = false;
      pendingCloseRestore = null;
      return;
    }
    const scroller = props.contentEl;
    if (isOpen !== prevOpen) {
      openFrameToken++;
      stopPinObserver();
      if (!isOpen) {
        stopTurnResizeObserver();
        stopRunwayObservers();
        pendingInitialFrame = false;
        const hadFramed = framedRequests.has(reqId);
        const saved = savedScrollByRequest.get(reqId);
        framedRequests.delete(reqId);
        savedScrollByRequest.delete(reqId);
        preOpenAnchorByRequest.delete(reqId);
        let restoreTop = saved ?? 0;
        if (scroller && hadFramed) {
          const span = threadSpanInScroller(scroller);
          // If the user explicitly scrolled past the history thread into the current request while
          // history was open, keep their current reading spot; otherwise restore pre-open scrollTop.
          if (span > 0 && scroller.scrollTop > span + 8) {
            restoreTop = scroller.scrollTop - span;
          }
        }
        pendingCloseRestore = { reqId, token: openFrameToken, top: Math.max(0, restoreTop) };
        return;
      }
      pendingCloseRestore = null;
      const savedScrollTop = scroller ? scroller.scrollTop : 0;
      savedScrollByRequest.set(reqId, savedScrollTop);
      framedRequests.delete(reqId);
      const pin = captureAnchorPin(reqId, openFrameToken, scroller);
      preOpenAnchorByRequest.set(reqId, {
        viewportY: pin.anchorViewportY,
        scrollTop: pin.savedScrollTop,
      });
      activePin = pin;
      return;
    }
    // Async arrival while already open (slow remote Mac fetch or Retry): capture a fresh live pin
    // synchronously BEFORE Vue mounts the turns into `.sh-list`, even if user scrolled while waiting.
    if (isOpen && prevCount === 0 && count > 0) {
      openFrameToken++;
      stopPinObserver();
      pendingInitialFrame = true;
      const preOpen = preOpenAnchorByRequest.get(reqId);
      const keepPreOpenNearTop = Boolean(
        preOpen && preOpen.scrollTop <= 48 && (!scroller || scroller.scrollTop <= 48),
      );
      activePin = captureAnchorPin(
        reqId,
        openFrameToken,
        scroller,
        keepPreOpenNearTop ? preOpen : undefined,
      );
    }
  },
  { flush: "sync" },
);

// Apply scroll pinning / framing / restoration immediately after Vue patches `.sh-thread`.
watch(
  () => [props.requestId, props.history.open.value] as const,
  ([reqId, isOpen], [prevReqId, prevOpen]) => {
    if (reqId !== prevReqId) {
      updateFarAbove();
      return;
    }
    if (isOpen === prevOpen) return;
    if (!isOpen) {
      clearBottomRunway();
      updateFarAbove();
      const restore = pendingCloseRestore;
      pendingCloseRestore = null;
      if (restore && restore.reqId === reqId && restore.token === openFrameToken && props.contentEl) {
        props.contentEl.scrollTop = restore.top;
      }
      return;
    }
    if (props.history.turns.value.length > 0 && !props.history.loading.value) {
      void scheduleInitialReveal(reqId, openFrameToken);
    } else if (!props.history.loading.value) {
      // Empty / disabled / error state opened directly: keep short bodies free of extra runway
      // and scroll to top so the banner is visible.
      stopPinObserver();
      stopRunwayObservers();
      clearBottomRunway();
      if (props.contentEl && props.contentEl.scrollTop > 0) {
        props.contentEl.scrollTo({ top: 0, behavior: "smooth" });
      }
      updateFarAbove();
    } else {
      // Still loading (slow remote Mac): keep runway off while only the loading bar is shown;
      // if user opened from near top, let the loading bar sit visibly at the top so they get
      // immediate feedback; if scrolled deeper, hold steady until turns arrive and then perform a
      // single smooth upward glide to reveal the history.
      stopRunwayObservers();
      clearBottomRunway();
      pendingInitialFrame = true;
      if (activePin && activePin.savedScrollTop > 48) {
        startPinObserver();
        repinCurrentRequest();
      } else {
        stopPinObserver();
      }
    }
  },
  { flush: "post" },
);

watch(
  () => [props.history.loading.value, props.history.turns.value.length] as const,
  ([isLoading, count]) => {
    if (pendingInitialFrame && !isLoading && props.history.open.value) {
      pendingInitialFrame = false;
      if (count > 0) {
        void scheduleInitialReveal(props.requestId, openFrameToken);
      } else {
        stopPinObserver();
        stopRunwayObservers();
        clearBottomRunway();
        const scroller = props.contentEl;
        if (scroller && scroller.scrollTop > 0) {
          scroller.scrollTo({ top: 0, behavior: "smooth" });
        }
        updateFarAbove();
      }
    } else {
      if (props.history.open.value && count > 0) {
        syncBottomRunway();
        startRunwayObservers();
        syncTurnResizeObserver();
      } else {
        stopRunwayObservers();
        clearBottomRunway();
      }
      updateFarAbove();
    }
  },
  { flush: "post" },
);

function onScroll() {
  if (popover.value) closePopover();
  snapshotDividerViewportY();
  updateFarAbove();
}

function onUserScrollIntent() {
  openFrameToken++;
  stopPinObserver();
}

watch(
  () => props.contentEl,
  (next, prev) => {
    if (prev && prev !== next) {
      stopRunwayObservers();
      clearBottomRunway(prev);
    }
    prev?.removeEventListener("scroll", onScroll);
    prev?.removeEventListener("wheel", onUserScrollIntent);
    prev?.removeEventListener("touchstart", onUserScrollIntent);
    next?.addEventListener("scroll", onScroll, { passive: true });
    next?.addEventListener("wheel", onUserScrollIntent, { passive: true });
    next?.addEventListener("touchstart", onUserScrollIntent, { passive: true });
    if (next && props.history.open.value && props.history.turns.value.length > 0) {
      syncBottomRunway();
      startRunwayObservers();
    }
    updateFarAbove();
  },
  { immediate: true },
);

function onDocClick(event: MouseEvent) {
  if (!popover.value) return;
  const target = event.target as Node | null;
  if (popoverEl.value && target && popoverEl.value.contains(target)) return;
  closePopover();
}

function onDocKeydown(event: KeyboardEvent) {
  if (event.key === "Escape" && popover.value) {
    event.preventDefault();
    event.stopPropagation();
    closePopover();
  }
}

onMounted(() => {
  document.addEventListener("click", onDocClick);
  document.addEventListener("keydown", onDocKeydown, true);
});

onBeforeUnmount(() => {
  stopPinObserver();
  stopTurnResizeObserver();
  stopRunwayObservers();
  clearBottomRunway();
  props.contentEl?.removeEventListener("scroll", onScroll);
  props.contentEl?.removeEventListener("wheel", onUserScrollIntent);
  props.contentEl?.removeEventListener("touchstart", onUserScrollIntent);
  document.removeEventListener("click", onDocClick);
  document.removeEventListener("keydown", onDocKeydown, true);
});

const emptyText = computed(() =>
  props.history.historyEnabled.value
    ? t("popup.sessionHistory.empty")
    : t("popup.sessionHistory.disabled"),
);

defineExpose({ scrollToCurrent, updateFarAbove, loadOlder: handleLoadOlder });
</script>

<template>
  <div
    v-if="history.open.value"
    ref="threadEl"
    class="sh-thread"
    data-session-history-thread
    @mousedown.capture="onThreadPointerDown"
  >
    <div class="sh-topbar" data-find-skip>
      <div class="sh-topbar-left">
        <span v-if="history.loading.value || history.loadingOlder.value" class="sh-status-text">
          {{ t("popup.sessionHistory.loading") }}
        </span>
        <template v-else-if="history.error.value">
          <span class="sh-error-text">{{ history.error.value }}</span>
          <button type="button" class="sh-tb-btn sh-tb-retry" @click="history.retry()">
            {{ t("popup.sessionHistory.retry") }}
          </button>
        </template>
        <span v-else-if="history.turns.value.length === 0" class="sh-status-text">
          {{ emptyText }}
        </span>
        <button
          v-else-if="history.more.value"
          type="button"
          class="sh-tb-btn sh-load-more"
          @click="handleLoadOlder"
        >
          <svg viewBox="0 0 24 24" aria-hidden="true"><path d="M12 19V5M6 11l6-6 6 6" /></svg>
          <span>{{ t("popup.sessionHistory.loadOlder") }}</span>
        </button>
        <span v-else class="sh-status-text">
          {{ t("popup.sessionHistory.beginning") }}
        </span>
      </div>

      <div class="sh-topbar-right">
        <button
          v-if="history.hasLongTurns.value"
          type="button"
          class="sh-tb-btn"
          @click="history.toggleAllLongTurns()"
        >
          {{
            history.allLongTurnsExpanded.value
              ? t("popup.sessionHistory.collapseLongMessages")
              : t("popup.sessionHistory.expandAllMessages")
          }}
        </button>
        <button
          v-if="openHistoryWindow"
          type="button"
          class="sh-tb-btn"
          @click="openHistoryWindow()"
        >
          {{ t("popup.sessionHistory.openWindow") }}
        </button>
        <button type="button" class="sh-tb-btn" @click="history.collapse()">
          {{ t("popup.sessionHistory.close") }}
        </button>
      </div>
    </div>

    <div v-if="history.turns.value.length > 0 && (catalogReady || widenSettled)" class="sh-list">
      <template v-for="(turn, index) in history.turns.value" :key="turn.id">
        <SessionHistoryTurn
          :ref="(el) => setTurnRef(turn.id, el)"
          :class="{ 'has-elapsed-after': Boolean(elapsedAfterTurn(index)) }"
          :turn="turn"
          :request-id="requestId"
          :history="history"
          :expanded="history.isTurnExpanded(turn.id)"
          :agent-kind="agentKind"
          :agent-label="agentLabel"
          :source-name="sourceName"
          @toggle-expand="history.toggleTurnExpanded($event)"
          @click-mark="onClickMark"
          @open-annotations="onOpenAnnotations"
        />
        <div
          v-if="elapsedAfterTurn(index)"
          class="sh-elapsed-gap"
          data-find-skip
        >
          <span>{{ elapsedAfterTurn(index) }}</span>
        </div>
      </template>
    </div>

    <div
      v-if="history.turns.value.length > 0 && elapsedBeforeCurrent"
      class="sh-elapsed-gap is-before-current"
      data-find-skip
    >
      <span>{{ elapsedBeforeCurrent }}</span>
    </div>

    <div
      v-if="history.turns.value.length > 0"
      ref="dividerEl"
      class="sh-current-divider"
      :class="{ 'has-elapsed-before': Boolean(elapsedBeforeCurrent) }"
      data-find-skip
    >
      <span>
        <i class="sh-current-dot" aria-hidden="true"></i>
        {{ t("popup.sessionHistory.currentRequest") }}
      </span>
    </div>

    <!-- Floating read-only annotation popover / jump list -->
    <Teleport to="body">
      <div
        v-if="popover"
        ref="popoverEl"
        class="sh-an-popover"
        role="dialog"
        :aria-label="t('popup.annotations.dialog')"
        :style="{ left: `${popover.left}px`, top: `${popover.top}px` }"
        @click.stop
      >
        <template v-if="popover.mode === 'detail'">
          <div class="sh-an-pop-head">
            <span>{{ t("popup.sessionHistory.readonlyAnnotation", { n: popover.number }) }}{{ popover.timeText ? ` · ${popover.timeText}` : "" }}</span>
            <button type="button" class="sh-an-pop-close" :aria-label="t('popup.preview.close')" @click="closePopover">×</button>
          </div>
          <div class="an-quote">{{ popover.quote }}</div>
          <pre class="sh-an-pop-note">{{ popover.note }}</pre>
        </template>
        <template v-else>
          <div class="sh-an-pop-head">
            <span>{{ t("popup.sessionHistory.annotationsJumpTitle") }}</span>
            <button type="button" class="sh-an-pop-close" :aria-label="t('popup.preview.close')" @click="closePopover">×</button>
          </div>
          <div v-if="popover.items.length" class="sh-an-pop-list">
            <button
              v-for="item in popover.items"
              :key="item.key"
              type="button"
              class="sh-an-pop-item"
              @click="item.run()"
            >
              <span class="an-num">{{ item.number }}</span>
              <span class="sh-an-pop-item-body">
                <span class="sh-an-pop-item-head" :class="{ 'is-att': item.isAttachment }">{{ item.header }}</span>
                <span class="sh-an-pop-item-note">{{ item.note }}</span>
              </span>
            </button>
          </div>
          <p v-if="popover.remoteMessageNoteCount > 0" class="sh-an-pop-remote-hint">
            {{ t("popup.sessionHistory.remoteMessageAnnotations", { n: popover.remoteMessageNoteCount }) }}
          </p>
        </template>
      </div>
    </Teleport>
  </div>
</template>
