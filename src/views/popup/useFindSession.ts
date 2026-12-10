// The engine of in-page find (spec docs/specs/popup-find.md): one session over the text of one or several participants.
// `usePopupFind` is the single-participant case (a standalone popup or a non-note request); a note visit shares one
// session among its notes (`createNoteVisitFind`), so the query, the current hit and the bar outlive any one note.
import { computed, nextTick, onScopeDispose, ref, shallowRef, watch, type Ref } from "vue";
import {
  applyFindMarks,
  clearFindMarks,
  findAllRanges,
  findHighlightableHits,
  setCurrentFindMark,
  scrollFindMarkIntoView,
  scrollFindRectIntoView,
  type FindFrame,
  type FindFrameSlot,
  type TextRange,
} from "../../lib/findInDom";
import type { HtmlFindKey } from "../../lib/htmlFind";
import { isMac, primaryModifierPressed } from "../../lib/platform";
import type { AttachmentFindAdapter, FindScope } from "./attachmentFind";

export interface FindSegment {
  /** Stable id for DOM roots: data-find-seg. */
  id: string;
  text: string;
  qIndex: number | null;
}

export interface FindParticipant {
  id: string;
  prefix: Readonly<Ref<string>>;
  segments(prefix: string): (FindSegment & { localId: string })[];
  revision: Readonly<Ref<unknown>>;
  reveal(index: number): void | Promise<void>;
  previewOpen?: Readonly<Ref<boolean>>;
  previewKey?: Readonly<Ref<string | null>>;
}

export interface FindMatch {
  ownerId: string;
  localSegmentId: string;
  segmentId: string;
  /** 0-based index among the text matches in this segment; -1 for a hit inside an embedded document. */
  occurrence: number;
  start: number;
  end: number;
  qIndex: number | null;
  /** A hit inside an embedded HTML preview: the document, and the hit's index among the document's own hits. */
  frame?: { handle: FindFrame; index: number };
}

const MAX_PREFILL = 200;
// Where the question scope lives: the popup's main column, or any region a page declares with `data-find-region`
// (the History window's record column), and the pane inside it that scrolls the text.
const QUESTION_REGION = '.popup-main, [data-find-region="question"]';
const QUESTION_READING_PANE = '.content, [data-find-region="question"]';
// The find runtime of an embedded document stops at this many hits; a document claiming more is not believed.
const MAX_FRAME_HITS = 50_000;

/** What the session last asked of an embedded document, so its answer is only used while it still applies. */
interface FrameCount {
  query: string;
  caseSensitive: boolean;
  epoch: number;
  total: number;
}

interface FrameJob {
  query: string;
  caseSensitive: boolean;
  epoch: number;
  done: Promise<void>;
}

function sameHit(a: FindMatch, b: FindMatch): boolean {
  return a.ownerId === b.ownerId && a.localSegmentId === b.localSegmentId && a.occurrence === b.occurrence
    && a.frame?.handle === b.frame?.handle && a.frame?.index === b.frame?.index;
}

export type FindSession = ReturnType<typeof useFindSession>;
export type FindBarState = Pick<FindSession,
  | "findScope" | "findStatus" | "findTotal" | "findQuery" | "findCaseSensitive"
  | "findCountLabel" | "findNoMatch" | "findInputEl"
  | "openFind" | "closeFind" | "goFind" | "onFindQueryInput" | "toggleFindCase"
>;

export function useFindSession(deps: {
  contentRef: Readonly<Ref<HTMLElement | null>>;
  participants: Readonly<Ref<readonly FindParticipant[]>>;
  active?: Readonly<Ref<boolean>>;
}) {
  const findActive = ref(false);
  const findQuery = ref("");
  const findCaseSensitive = ref(false);
  /** 0-based into matches; -1 when none. */
  const findCurrent = ref(-1);
  const findInputEl = ref<HTMLInputElement | null>(null);
  // Shallow: the list is only ever replaced, and a hit in an embedded document holds that document's handle, which
  // must stay the object the page registered (a reactive proxy of it would never equal the original).
  const matches = shallowRef<FindMatch[]>([]);
  const findScope = ref<FindScope>("question");
  const lastRegion = ref<FindScope>("question");
  const registeredAttachment = shallowRef<{ ownerId: string; adapter: AttachmentFindAdapter } | null>(null);
  const attachment = computed(() => registeredAttachment.value?.adapter);
  const previewOwner = computed(() => deps.participants.value.find(p => p.previewOpen?.value));
  let restoreAttachmentFocus: FindParticipant | undefined;
  let markedRoot: HTMLElement | null = null;
  let restoreFocusEl: HTMLElement | null = null;
  let applyToken = 0;
  const isActive = () => deps.active?.value !== false;

  // Embedded HTML previews search themselves: their counts arrive later and are merged into `matches` in reading order.
  const frameCounts = new WeakMap<FindFrame, FrameCount>();
  const frameJobs = new WeakMap<FindFrame, FrameJob>();
  // The hit each document shows as current (-1: none); absent until the document has answered a search.
  const frameShown = new WeakMap<FindFrame, number>();
  const paintedFrames = new Set<FindFrame>();
  // The documents among the last rebuilt matches, whether or not they have hits.
  let activeFrames: FindFrame[] = [];
  // Bumped whenever the documents' highlights are cleared, so answers to older searches are not taken for current ones.
  let frameEpoch = 0;
  const pendingFrames = ref(0);

  const findTotal = computed(() => findScope.value === "attachment" ? attachment.value?.state.value.total ?? 0 : matches.value.length);
  const current = computed(() => findScope.value === "attachment" ? attachment.value?.state.value.current ?? -1 : findCurrent.value);
  const findStatus = computed(() => findScope.value === "attachment" ? attachment.value?.state.value.status ?? "loading" : "ready");
  // With nothing found yet and a document still counting (or still to answer its first search), the answer is not
  // "no match": the bar shows neither a count nor a verdict until it is known, and adds no text of its own.
  const findPending = computed(() => findScope.value === "attachment"
    ? attachment.value?.state.value.pending === true
    : matches.value.length === 0 && pendingFrames.value > 0);
  const findCountLabel = computed(() => {
    const n = findTotal.value;
    if (!findQuery.value || findStatus.value !== "ready") return "";
    if (n === 0) return findPending.value ? "" : "0/0";
    return `${current.value + 1}/${n}`;
  });
  const findNoMatch = computed(
    () =>
      findActive.value && findStatus.value === "ready" && findQuery.value.length > 0 && findTotal.value === 0
      && !findPending.value,
  );

  function buildSegments(participant: FindParticipant) {
    return participant.segments(participant.prefix.value);
  }

  function segmentHits(seg: FindSegment, query: string): { ranges: TextRange[]; frames: FindFrameSlot[] } {
    const root = deps.contentRef.value;
    const element = root?.querySelector(
      `[data-find-seg="${CSS.escape(seg.id)}"]`,
    ) as HTMLElement | null;
    return element
      ? findHighlightableHits(element, query, findCaseSensitive.value)
      : { ranges: findAllRanges(seg.text, query, findCaseSensitive.value), frames: [] };
  }

  /** The hits an embedded document is known to have for this search; null while it has not answered it. */
  function knownFrameTotal(frame: FindFrame, query: string): number | null {
    const known = frameCounts.get(frame);
    if (!known || known.epoch !== frameEpoch || known.query !== query || known.caseSensitive !== findCaseSensitive.value) {
      return null;
    }
    return known.total;
  }

  function rebuildMatches(): void {
    const q = findQuery.value;
    const next: FindMatch[] = [];
    const frames = new Set<FindFrame>();
    const unanswered = new Set<FindFrame>();
    if (q) {
      for (const participant of deps.participants.value) {
        for (const seg of buildSegments(participant)) {
          const { ranges, frames: slots } = segmentHits(seg, q);
          const where = { ownerId: participant.id, localSegmentId: seg.localId, segmentId: seg.id, qIndex: seg.qIndex };
          // A document's hits stand where the document does, so they read in order with the text around it.
          let slot = 0;
          const takeFramesUpTo = (offset: number) => {
            for (; slot < slots.length && slots[slot]!.offset <= offset; slot++) {
              const { frame, offset: at } = slots[slot]!;
              frames.add(frame);
              const total = knownFrameTotal(frame, q);
              if (total === null) unanswered.add(frame);
              for (let index = 0; index < (total ?? 0); index++) {
                next.push({ ...where, occurrence: -1, start: at, end: at, frame: { handle: frame, index } });
              }
            }
          };
          ranges.forEach((r, occurrence) => {
            takeFramesUpTo(r.start);
            next.push({ ...where, occurrence, start: r.start, end: r.end });
          });
          takeFramesUpTo(Number.POSITIVE_INFINITY);
        }
      }
    }
    activeFrames = [...frames];
    matches.value = next;
    if (next.length === 0) {
      findCurrent.value = -1;
    } else if (findCurrent.value < 0 || findCurrent.value >= next.length) {
      findCurrent.value = 0;
    }
    if (unanswered.size) requestFrameCounts([...unanswered], q);
  }

  /**
   * Ask the documents that have not answered this search to count and paint their hits. They answer on their own
   * time: nothing waits for them, and what they report is merged in when it arrives (see `onFrameCounted`).
   */
  function requestFrameCounts(frames: FindFrame[], query: string): void {
    const caseSensitive = findCaseSensitive.value;
    for (const frame of frames) {
      const running = frameJobs.get(frame);
      if (running && running.query === query && running.caseSensitive === caseSensitive && running.epoch === frameEpoch) continue;
      const job: FrameJob = { query, caseSensitive, epoch: frameEpoch, done: Promise.resolve() };
      frameJobs.set(frame, job);
      paintedFrames.add(frame);
      pendingFrames.value++;
      job.done = frame.find(query, caseSensitive, false, -1).then((result) => {
        pendingFrames.value--;
        if (frameJobs.get(frame) === job) frameJobs.delete(frame);
        // Null: a newer request, a clear or the document going away overtook this one.
        if (!result || job.epoch !== frameEpoch) return;
        frameCounts.set(frame, { query, caseSensitive, epoch: job.epoch, total: Math.min(result.total, MAX_FRAME_HITS) });
        frameShown.set(frame, result.current);
        onFrameCounted();
      });
    }
  }

  /**
   * A document's count arrived: merge it into the matches. The hit the reader is on stays where it is (only its
   * number changes), so nothing scrolls under them as answers trickle in; a search that had nothing to land on yet
   * lands on the first hit that turns up.
   */
  function onFrameCounted(): void {
    if (!findActive.value || findScope.value !== "question" || !isActive() || !findQuery.value) return;
    if (matches.value[findCurrent.value]) {
      repaintHighlights();
      return;
    }
    rebuildMatches();
    if (matches.value.length === 0) return;
    findCurrent.value = 0;
    void navigateToCurrent();
  }

  /**
   * Rebuild after the DOM (not the query) changed, keeping the same logical match current.
   * Segment texts are re-read from whatever is mounted, so indices may shift (e.g. a
   * sequential question mounting swaps raw Markdown for rendered text); the current match is
   * therefore re-identified within its member even when the DOM segment id changes.
   */
  function rebuildMatchesKeepingCurrent(): void {
    const anchor = matches.value[findCurrent.value] ?? null;
    rebuildMatches();
    if (!anchor) return;
    const idx = matches.value.findIndex((m) => sameHit(m, anchor));
    if (idx >= 0) findCurrent.value = idx;
    else if (matches.value.length > 0) findCurrent.value = 0;
    else findCurrent.value = -1;
  }

  async function revealMatch(match: FindMatch): Promise<void> {
    if (match.qIndex === null) return;
    const participant = deps.participants.value.find(p => p.id === match.ownerId)!;
    await participant.reveal(match.qIndex);
  }

  /** Re-wrap marks on the mounted DOM and style the current one; returns that mark, if mounted. */
  function paintMarks(root: HTMLElement): HTMLElement | null {
    const query = findQuery.value;
    const caseSensitive = findCaseSensitive.value;
    clearFindMarks(root);

    const segs = deps.participants.value.flatMap(buildSegments);
    const allMarks: HTMLElement[] = [];
    for (const seg of segs) {
      const el = root.querySelector(
        `[data-find-seg="${CSS.escape(seg.id)}"]`,
      ) as HTMLElement | null;
      if (!el) continue;
      allMarks.push(...applyFindMarks(el, query, caseSensitive));
    }

    const mi = findCurrent.value;
    if (mi < 0 || mi >= matches.value.length) {
      setCurrentFindMark(allMarks, -1);
      return null;
    }
    const m = matches.value[mi]!;
    // A hit inside an embedded document is shown by the document itself.
    if (m.frame) {
      setCurrentFindMark(allMarks, -1);
      return null;
    }
    const segEl = root.querySelector(
      `[data-find-seg="${CSS.escape(m.segmentId)}"]`,
    ) as HTMLElement | null;
    let currentEl: HTMLElement | null = null;
    if (segEl) {
      const segMarks = Array.from(
        segEl.querySelectorAll<HTMLElement>("[data-popup-find]"),
      );
      currentEl = segMarks[m.occurrence] ?? null;
    }
    setCurrentFindMark(allMarks, currentEl ? allMarks.indexOf(currentEl) : -1);
    return currentEl;
  }

  /**
   * Bring the current match on screen (user navigation: open / typing / next-prev / Aa):
   * reveal its question when hidden, repaint marks, then scroll the mark into view. Only this
   * path moves the viewport; passive repaints never do, otherwise every scroll-spy tick in
   * vertical mode (which rewrites `currentQ`) would drag the user back to the match.
   */
  async function navigateToCurrent(): Promise<void> {
    const token = ++applyToken;
    const root = deps.contentRef.value;
    if (markedRoot && markedRoot !== root) {
      clearFindMarks(markedRoot);
    }
    markedRoot = root;

    if (!findActive.value || findScope.value !== "question" || deps.active?.value === false || !root || !findQuery.value) {
      clearMarks(root);
      return;
    }

    const anchor = matches.value[findCurrent.value] ?? null;
    if (anchor) {
      await revealMatch(anchor);
      if (token !== applyToken || findScope.value !== "question" || !isActive()) return;
      // After a sequential switch, re-read DOM-backed segment texts.
      rebuildMatchesKeepingCurrent();
    }

    await nextTick();
    if (token !== applyToken || findScope.value !== "question" || !isActive()) return;
    const currentEl = paintMarks(root);
    // A text hit is brought into view at once: no document is waited for, whatever it is doing.
    const inFrame = syncFrames(true);
    if (currentEl) {
      scrollFindMarkIntoView(currentEl, root, 48);
    } else if (matches.value[findCurrent.value]?.frame) {
      const place = await inFrame;
      if (token !== applyToken || findScope.value !== "question" || !isActive()) return;
      if (place) scrollFindRectIntoView(place, root, 48);
    }
  }

  /**
   * Show the current hit in the embedded document that holds it, and none in the others. With `navigate` the
   * document also brings the hit into view, and where the hit then is on screen is returned, for the reading pane to
   * scroll to; without it (a passive repaint) nothing moves. Every document is told at once, none waits for another.
   */
  function syncFrames(navigate: boolean): Promise<{ top: number; bottom: number } | null> {
    const target = matches.value[findCurrent.value]?.frame;
    let place: Promise<{ top: number; bottom: number } | null> = Promise.resolve(null);
    // The documents that give the current hit up are told first, so at no time are there two showing one.
    const frames = [...activeFrames].sort((a, b) => Number(a === target?.handle) - Number(b === target?.handle));
    for (const frame of frames) {
      const want = frame === target?.handle ? target.index : -1;
      const reveal = navigate && want >= 0;
      // A document still counting is told nothing: its count restarts which hit it shows, and would be overtaken.
      if (frameJobs.has(frame)) continue;
      const shown = frameShown.get(frame);
      if (shown === undefined || (shown === want && !reveal)) continue;
      // Remembered when asked, not when answered: a later passive repaint must not send a second request that
      // would overtake this one (a document keeps only the newest) and cost it its scroll into view.
      frameShown.set(frame, want);
      const asked = frame.select(want, reveal);
      void asked.then((result) => { if (result) frameShown.set(frame, result.current); });
      if (!reveal) continue;
      place = asked.then((result) => {
        const box = result ? frame.bounds() : null;
        if (!result || !box) return null;
        return result.rect
          ? { top: box.top + result.rect.top, bottom: box.top + result.rect.top + result.rect.height }
          : { top: box.top, bottom: box.bottom };
      });
    }
    return place;
  }

  function clearFrames(): void {
    frameEpoch++;
    for (const frame of paintedFrames) {
      frameShown.delete(frame);
      frame.findClear();
    }
    paintedFrames.clear();
    activeFrames = [];
  }

  /** Remove every highlight of the session: the marks in the page and the ones the embedded documents paint. */
  function clearMarks(root: HTMLElement | null): void {
    if (root) clearFindMarks(root);
    clearFrames();
  }

  /**
   * Repaint after the mounted DOM changed underneath an open session (Markdown re-render,
   * sequential question mounted, source toggle, scroll-spy in sequential mode). Keeps the same
   * logical match current but does not reveal or scroll: the user may have deliberately moved
   * elsewhere, and a match on an unmounted question simply has no styled mark until the next
   * Enter / ⌘G navigates back to it. Never cancels an in-flight navigation.
   */
  function repaintHighlights(): void {
    const root = deps.contentRef.value;
    if (markedRoot && markedRoot !== root) {
      clearFindMarks(markedRoot);
    }
    markedRoot = root;
    if (!findActive.value || findScope.value !== "question" || deps.active?.value === false || !root || !findQuery.value) {
      clearMarks(root);
      return;
    }
    rebuildMatchesKeepingCurrent();
    paintMarks(root);
    void syncFrames(false);
  }

  function openFind(prefillFromSelection = true, target: FindScope = lastRegion.value, nativeSelection?: string): void {
    if (target === "attachment" && !previewOwner.value) target = "question";
    const wasActive = findActive.value;
    const changed = findScope.value !== target;
    const active = document.activeElement;
    if (!wasActive && active instanceof HTMLElement && !active.closest(".popup-find-bar")) {
      restoreFocusEl = active;
      restoreAttachmentFocus = target === "attachment" ? previewOwner.value : undefined;
    }

    let prefill = "";
    if (prefillFromSelection && !wasActive) {
      const sel = window.getSelection();
      const region = sel?.anchorNode?.parentElement?.closest(target === "attachment" ? ".attachment-preview-body" : QUESTION_READING_PANE);
      const validSelection = region && deps.contentRef.value?.contains(region) && sel?.focusNode
        && deps.contentRef.value.contains(sel.focusNode) && !sel.anchorNode?.parentElement?.closest("textarea, input");
      // A selection made inside an embedded document is not the window's; the document reports it with the key.
      const t = target === "attachment" ? nativeSelection ?? attachment.value?.selection() ?? ""
        : nativeSelection || (validSelection ? sel?.toString().trim() ?? "" : "");
      if (t) prefill = t.slice(0, MAX_PREFILL);
    }

    // Already open in this scope: focus the existing search input.
    if (wasActive && !changed) {
      findInputEl.value?.focus({ preventScroll: true });
      findInputEl.value?.select();
      return;
    }

    findActive.value = true;
    findScope.value = target;
    applyToken++;
    clearMarks(markedRoot);
    attachment.value?.clear();
    if (target === "attachment") {
      if (prefill) findQuery.value = prefill;
      attachment.value?.search(findQuery.value, findCaseSensitive.value, true);
      void nextTick(() => { findInputEl.value?.focus({ preventScroll: true }); findInputEl.value?.select(); });
      return;
    }
    if (prefill) {
      findQuery.value = prefill;
      rebuildMatches();
      findCurrent.value = matches.value.length > 0 ? 0 : -1;
    } else if (findQuery.value) {
      rebuildMatches(); findCurrent.value = matches.value.length ? 0 : -1;
    } else {
      matches.value = [];
      findCurrent.value = -1;
    }

    // FindBar focuses its input on mount; navigation waits for the searchable DOM.
    void nextTick(async () => {
      await navigateToCurrent();
    });
  }

  function closeFind(): void {
    findActive.value = false;
    findQuery.value = "";
    findCurrent.value = -1;
    matches.value = [];
    findCaseSensitive.value = false;
    attachment.value?.clear();
    applyToken++;
    clearMarks(markedRoot);
    markedRoot = null;
    const restore = restoreFocusEl;
    const nativeRestore = restoreAttachmentFocus;
    restoreAttachmentFocus = undefined;
    restoreFocusEl = null;
    void nextTick(() => {
      if (deps.active?.value === false) return;
      if (nativeRestore && nativeRestore === previewOwner.value) attachment.value?.restoreFocus();
      else if (restore && document.contains(restore)) {
        try {
          restore.focus({ preventScroll: true });
        } catch {
          /* ignore */
        }
      }
    });
  }

  async function goFind(delta: number): Promise<void> {
    if (!findActive.value) return;
    if (findScope.value === "attachment") { await attachment.value?.go(delta); return; }
    const n = matches.value.length;
    if (n === 0) return;
    const cur = findCurrent.value < 0 ? 0 : findCurrent.value;
    findCurrent.value = (cur + delta + n * 10) % n;
    await navigateToCurrent();
  }

  function onFindQueryInput(value: string): void {
    findQuery.value = value;
    if (findScope.value === "attachment") { attachment.value?.search(value, findCaseSensitive.value, true); return; }
    rebuildMatches();
    findCurrent.value = matches.value.length > 0 ? 0 : -1;
    void navigateToCurrent();
  }

  function toggleFindCase(): void {
    findCaseSensitive.value = !findCaseSensitive.value;
    if (findScope.value === "attachment") { attachment.value?.search(findQuery.value, findCaseSensitive.value, true, false); return; }
    const prev = matches.value[findCurrent.value];
    rebuildMatches();
    const idx = prev
      ? matches.value.findIndex(
        (m) =>
          m.segmentId === prev.segmentId &&
          m.start === prev.start &&
          m.end === prev.end &&
          m.frame?.handle === prev.frame?.handle &&
          m.frame?.index === prev.frame?.index,
      )
      : -1;
    findCurrent.value = idx >= 0 ? idx : matches.value.length > 0 ? 0 : -1;
    void navigateToCurrent();
  }

  /** Returns true if the event was handled. */
  function handleFindKeydown(e: KeyboardEvent): boolean {
    if (e.isComposing || e.keyCode === 229) return false;
    const mod = isMac ? e.metaKey : e.ctrlKey;
    const key = e.key.length === 1 ? e.key.toLowerCase() : e.key;

    // ⌘/Ctrl+F — open or refocus (no alt/shift).
    if (mod && !e.altKey && !e.shiftKey && key === "f") {
      e.preventDefault();
      const inBar = e.target instanceof Element && !!e.target.closest(".popup-find-bar");
      openFind(true, inBar && findActive.value ? findScope.value : lastRegion.value);
      return true;
    }

    if (!findActive.value) return false;

    // ⌘/Ctrl+G next, ⌘/Ctrl+Shift+G prev
    if (mod && !e.altKey && (key === "g" || e.key === "g" || e.key === "G")) {
      e.preventDefault();
      void goFind(e.shiftKey ? -1 : 1);
      return true;
    }

    if (e.key === "Escape") {
      e.preventDefault();
      closeFind();
      return true;
    }

    const inFindInput =
      e.target instanceof HTMLElement &&
      e.target.closest(".popup-find-bar") !== null;

    if (inFindInput && e.key === "Enter" && !mod && !e.altKey) {
      e.preventDefault();
      void goFind(e.shiftKey ? -1 : 1);
      return true;
    }

    return false;
  }

  // A shape change can move or rename the member's DOM segments in the same patch.
  watch(
    () => [deps.contentRef.value, deps.participants.value.map(p => [p.id, p.prefix.value, p.revision.value])] as const,
    () => {
      if (!findActive.value || findScope.value !== "question" || !findQuery.value) return;
      repaintHighlights();
    },
    { flush: "post" },
  );

  /**
   * A find shortcut typed inside an embedded document, where the window's own key handler never sees it. The document
   * only forwards the keys; the caller has already decided that the window accepts input.
   */
  function handleFrameKey(key: HtmlFindKey, selection: string): void {
    if (!isActive()) return;
    if (key.key !== "Escape" && (!primaryModifierPressed(key) || key.altKey)) return;
    if (key.key === "f") {
      if (!key.shiftKey) openFind(true, "question", selection);
      return;
    }
    if (!findActive.value || findScope.value !== "question") return;
    if (key.key === "g") void goFind(key.shiftKey ? -1 : 1);
    else closeFind();
  }

  function noteFindRegion(region: FindScope): void { lastRegion.value = region; }
  let findTabFocus = false;
  function noteFindInteraction(event: Event): void {
    if (!isActive()) return;
    const element = event.target instanceof Element ? event.target : null;
    if (!element || element.closest(".popup-find-bar")) return;
    if (event instanceof KeyboardEvent) {
      // Pressing a shortcut modifier must not let a stale DOM focus reclaim the region.
      if (["Meta", "Control", "Alt", "Shift"].includes(event.key)) return;
      findTabFocus = event.key === "Tab";
      const mod = isMac ? event.metaKey : event.ctrlKey;
      if (mod && ["f", "g"].includes(event.key.toLowerCase())) return;
    } else if (event.type === "focusin") {
      if (!findTabFocus) return;
      findTabFocus = false;
    }
    if (element.closest(".attachment-preview")) noteFindRegion("attachment");
    else if (element.closest(QUESTION_REGION) && !element.closest(".navbar")) noteFindRegion("question");
  }
  function registerAttachmentFind(ownerId: string, adapter: AttachmentFindAdapter | null): void {
    if (!adapter && registeredAttachment.value?.ownerId !== ownerId) return;
    attachment.value?.clear();
    registeredAttachment.value = adapter ? { ownerId, adapter } : null;
    if (adapter && findActive.value && findScope.value === "attachment") adapter.search(findQuery.value, findCaseSensitive.value, false);
  }
  watch(() => previewOwner.value?.previewKey?.value ?? null, key => {
    if (key !== null && isActive()) lastRegion.value = "attachment";
  }, { flush: "sync" });
  watch(previewOwner, (owner, previous) => {
    if (previous) {
      if (findActive.value && findScope.value === "attachment") closeFind();
      lastRegion.value = "question";
    }
    if (owner?.previewKey?.value != null && isActive()) lastRegion.value = "attachment";
  }, { flush: "sync" });
  if (deps.active) watch(deps.active, active => {
    applyToken++;
    if (!active) { clearMarks(markedRoot); attachment.value?.clear(); }
    else if (findActive.value) {
      if (findScope.value === "attachment") attachment.value?.search(findQuery.value, findCaseSensitive.value, false, false);
      else void nextTick(repaintHighlights);
    }
  }, { flush: "sync" });

  onScopeDispose(() => {
    applyToken++;
    clearMarks(markedRoot);
    markedRoot = null;
  }, true);

  return {
    findActive,
    findScope,
    noteFindInteraction,
    findStatus,
    noteFindRegion,
    registerAttachmentFind,
    findQuery,
    findCaseSensitive,
    findCurrent: current,
    findTotal,
    findCountLabel,
    findNoMatch,
    findInputEl,
    openFind,
    closeFind,
    goFind,
    onFindQueryInput,
    toggleFindCase,
    handleFindKeydown,
    handleFrameKey,
    /** Repaint after the DOM settled (sequential transition, Markdown update); never scrolls. */
    refreshFind: () => {
      if (!findActive.value) return;
      if (findScope.value === "attachment") attachment.value?.refresh();
      else repaintHighlights();
    },
  };
}
