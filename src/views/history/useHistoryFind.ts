// In-page find of the History window (docs/specs/popup-find.md): one find session over the record on screen.
//
// The record's text is not rebuilt from data here. HistoryDetail marks every block that holds searchable text with
// `data-find-seg`, and the segments are read from those blocks in reading order: what the page shows is what is
// found, and a block added to the detail takes part without a change in this file. The embedded HTML cards and the
// attachment panel come with the session itself, exactly as they do in the Popup.
import { computed, shallowRef, watch, type Ref } from "vue";
import { collectFindableText } from "../../lib/findInDom";
import type { AttachmentFindAdapter } from "../popup/attachmentFind";
import { useFindSession, type FindParticipant } from "../popup/useFindSession";

/** The searchable blocks under `root`, outermost first and in document order. */
function recordSegments(root: HTMLElement | null): ReturnType<FindParticipant["segments"]> {
  if (!root) return [];
  const segments: ReturnType<FindParticipant["segments"]> = [];
  for (const block of root.querySelectorAll<HTMLElement>("[data-find-seg]")) {
    // A block inside another one is found with it; counting it twice would double its hits.
    if (block.parentElement?.closest("[data-find-seg]")) continue;
    const id = block.getAttribute("data-find-seg")!;
    segments.push({ id, localId: id, text: collectFindableText(block), qIndex: null });
  }
  return segments;
}

export function useHistoryFind(deps: {
  /** The pane that scrolls the record (the find paints and scrolls inside it). */
  contentRef: Readonly<Ref<HTMLElement | null>>;
  /** The record on screen, by identity: a reloaded copy of it may read differently, so the marks are redone. */
  record: Readonly<Ref<unknown>>;
  /** Id of the record on screen; another record starts the search over from its first hit. */
  recordId: Readonly<Ref<string | null>>;
  previewOpen: Readonly<Ref<boolean>>;
  previewKey: Readonly<Ref<string | null>>;
}) {
  const participant: FindParticipant = {
    id: "history",
    prefix: shallowRef(""),
    segments: () => recordSegments(deps.contentRef.value),
    revision: computed(() => deps.record.value),
    reveal: () => {},
    previewOpen: deps.previewOpen,
    previewKey: computed(() => (deps.previewOpen.value ? deps.previewKey.value : null)),
  };
  const session = useFindSession({ contentRef: deps.contentRef, participants: shallowRef([participant]) });

  // The bar stays open across records, as a browser's does: the new record is searched for the same words and the
  // reader is taken to its first hit, not left where the old record's current hit would have been.
  watch(deps.recordId, () => {
    if (session.findActive.value && session.findScope.value === "question" && session.findQuery.value) {
      session.onFindQueryInput(session.findQuery.value);
    }
  }, { flush: "post" });

  return {
    ...session,
    registerAttachmentFind: (adapter: AttachmentFindAdapter | null) => session.registerAttachmentFind(participant.id, adapter),
  };
}

export type HistoryFind = ReturnType<typeof useHistoryFind>;
