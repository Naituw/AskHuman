// Reactive state manager for attachment document annotations and image marks
// (docs/specs/attachment-annotations.md). Shared by Popup (editable) and History (read-only).
import { computed, ref, type Ref } from "vue";
import {
  MAX_ATTACHMENT_ANNOTATIONS_PER_TARGET,
  MAX_ATTACHMENT_NOTE_CHARS,
  MAX_TOTAL_ANNOTATIONS,
  isValidGeometry,
  renumberMarks,
  targetKey,
  targetLabel,
  type ImageAnnotationTool,
} from "../../lib/attachmentAnnotations";
import type {
  HtmlAnnotationEntry,
  HtmlAnnotationKind,
  HtmlAnnotationTool,
  HtmlViewport,
} from "../../lib/htmlAnnotations";
import type {
  AttachmentAnnotationGroup,
  AttachmentAnnotationTarget,
  DiffSide,
  ImageMark,
  ImageMarkGeometry,
  TextAnnotationViewMode,
  TextAttachmentEntry,
} from "../../lib/types";

export interface LocalTextAttachmentNote extends TextAttachmentEntry {
  id: number;
  target: AttachmentAnnotationTarget;
  targetKey: string;
  viewMode: TextAnnotationViewMode;
  start: number;
  end: number;
  anchored: boolean;
}

export interface LocalImageMark extends ImageMark {
  id: string;
}

export interface LocalImageMarkSet {
  target: AttachmentAnnotationTarget;
  marks: LocalImageMark[];
  undoStack: LocalImageMark[][];
}

export type LocalHtmlAnnotationEntry = HtmlAnnotationEntry & {
  id: string;
};

export interface LocalHtmlAnnotationSet {
  target: AttachmentAnnotationTarget;
  viewport?: HtmlViewport;
  entries: LocalHtmlAnnotationEntry[];
}

export interface PendingLocateRequest {
  token: number;
  target: AttachmentAnnotationTarget;
  targetKey: string;
  kind: "text" | "image" | "html";
  viewMode?: TextAnnotationViewMode;
  noteId?: number;
  markId?: string;
  htmlEntryId?: string;
  lineStart?: number;
  quote?: string;
}

export interface DrawerAttachmentGroup {
  key: string;
  kind: "text" | "image" | "html";
  target: AttachmentAnnotationTarget;
  label: string;
  textNotes: LocalTextAttachmentNote[];
  imageMarks: LocalImageMark[];
  htmlEntries: LocalHtmlAnnotationEntry[];
}

export interface AttachmentAnnotationsOptions {
  /** Whether editing/creating attachment annotations is allowed (false in History or non-annotatable asks). */
  enabled: Ref<boolean>;
  /** Read-only replay mode (History window). */
  readonly?: boolean;
  /** Number of message-level annotations counted toward the 300-item per-request quota. */
  messageAnnotationCount?: () => number;
  /** Callback to open/switch the preview panel when clicking a row in the unified drawer. */
  onOpenTarget?: (target: AttachmentAnnotationTarget, viewMode?: TextAnnotationViewMode) => void;
}

export function useAttachmentAnnotations(options: AttachmentAnnotationsOptions) {
  const readonly = !!options.readonly;
  const textNotes = ref<LocalTextAttachmentNote[]>([]);
  const imageSets = ref<Record<string, LocalImageMarkSet>>({});
  const htmlSets = ref<Record<string, LocalHtmlAnnotationSet>>({});
  const activeTool = ref<ImageAnnotationTool>("browse");
  const activeHtmlTool = ref<HtmlAnnotationTool>("browse");
  const activeMarkId = ref<string | null>(null);
  const activeHtmlEntryId = ref<string | null>(null);
  const flashMarkId = ref<string | null>(null);
  const pendingLocate = ref<PendingLocateRequest | null>(null);

  let nextTextId = 1;
  let nextMarkSeq = 1;
  let nextHtmlSeq = 1;
  let locateToken = 0;
  let flashTimer: ReturnType<typeof setTimeout> | undefined;

  const messageCount = () => options.messageAnnotationCount?.() ?? 0;

  const attachmentAnnotationCount = computed(() => {
    let count = textNotes.value.length;
    for (const set of Object.values(imageSets.value)) {
      count += set.marks.length;
    }
    for (const set of Object.values(htmlSets.value)) {
      count += set.entries.length;
    }
    return count;
  });

  const hasAttachmentAnnotations = computed(() => attachmentAnnotationCount.value > 0);

  function countForKey(key: string): number {
    const textCount = textNotes.value.filter((n) => n.targetKey === key).length;
    const imgCount = imageSets.value[key]?.marks.length ?? 0;
    const htmlCount = htmlSets.value[key]?.entries.length ?? 0;
    return textCount + imgCount + htmlCount;
  }

  function countForAttachment(index: number, path?: string): number {
    let count = 0;
    for (const note of textNotes.value) {
      if (
        note.target.kind === "attachment" &&
        ((path && note.target.path === path) || note.target.index === index)
      ) {
        count++;
      }
    }
    for (const set of Object.values(imageSets.value)) {
      if (
        set.target.kind === "attachment" &&
        ((path && set.target.path === path) || set.target.index === index)
      ) {
        count += set.marks.length;
      }
    }
    for (const set of Object.values(htmlSets.value)) {
      if (
        set.target.kind === "attachment" &&
        ((path && set.target.path === path) || set.target.index === index)
      ) {
        count += set.entries.length;
      }
    }
    return count;
  }

  function countForInlineHtml(blockIndex: number): number {
    const key = targetKey({ kind: "inlineHtml", blockIndex });
    return htmlSets.value[key]?.entries.length ?? 0;
  }

  function countForReplyImage(questionIndex: number, imageIndex: number): number {
    const key = targetKey({ kind: "replyImage", questionIndex, imageIndex });
    return imageSets.value[key]?.marks.length ?? 0;
  }

  function canAddForKey(key: string): boolean {
    if (readonly || !options.enabled.value) return false;
    if (countForKey(key) >= MAX_ATTACHMENT_ANNOTATIONS_PER_TARGET) return false;
    if (messageCount() + attachmentAnnotationCount.value >= MAX_TOTAL_ANNOTATIONS) return false;
    return true;
  }

  // ===== Document (text / Markdown / diff) annotations =====

  function textNotesFor(key: string, viewMode?: TextAnnotationViewMode): LocalTextAttachmentNote[] {
    return textNotes.value.filter(
      (n) => n.targetKey === key && (viewMode === undefined || n.viewMode === viewMode),
    );
  }

  function addTextNote(input: {
    target: AttachmentAnnotationTarget;
    viewMode: TextAnnotationViewMode;
    quote: string;
    note: string;
    lineStart?: number;
    lineEnd?: number;
    heading?: string;
    diffSide?: DiffSide;
    start?: number;
    end?: number;
  }): LocalTextAttachmentNote | null {
    const key = targetKey(input.target);
    if (!canAddForKey(key)) return null;
    const quote = input.quote.trim();
    const note = input.note.trim().slice(0, MAX_ATTACHMENT_NOTE_CHARS);
    if (!quote || !note) return null;
    const created: LocalTextAttachmentNote = {
      id: nextTextId++,
      target: { ...input.target },
      targetKey: key,
      viewMode: input.viewMode,
      quote,
      note,
      lineStart: input.lineStart,
      lineEnd: input.lineEnd,
      heading: input.heading,
      diffSide: input.diffSide,
      start: input.start ?? 0,
      end: input.end ?? 0,
      anchored: true,
    };
    textNotes.value = [...textNotes.value, created];
    return created;
  }

  function updateTextNote(id: number, noteText: string): boolean {
    if (readonly) return false;
    const trimmed = noteText.trim().slice(0, MAX_ATTACHMENT_NOTE_CHARS);
    if (!trimmed) return false;
    const hit = textNotes.value.find((n) => n.id === id);
    if (!hit) return false;
    hit.note = trimmed;
    textNotes.value = [...textNotes.value];
    return true;
  }

  function removeTextNote(id: number): boolean {
    if (readonly) return false;
    const next = textNotes.value.filter((n) => n.id !== id);
    if (next.length === textNotes.value.length) return false;
    textNotes.value = next;
    return true;
  }

  // ===== Image marks =====

  function marksForTarget(target: AttachmentAnnotationTarget | null): LocalImageMark[] {
    if (!target) return [];
    return imageSets.value[targetKey(target)]?.marks ?? [];
  }

  function canUndoForTarget(target: AttachmentAnnotationTarget | null): boolean {
    if (readonly || !target) return false;
    return (imageSets.value[targetKey(target)]?.undoStack.length ?? 0) > 0;
  }

  function cloneMarks(marks: LocalImageMark[]): LocalImageMark[] {
    return marks.map((m) => ({
      ...m,
      geometry: { ...m.geometry },
    }));
  }

  function addImageMark(
    target: AttachmentAnnotationTarget,
    geometry: ImageMarkGeometry,
    note?: string,
  ): LocalImageMark | null {
    const key = targetKey(target);
    if (!canAddForKey(key) || !isValidGeometry(geometry)) return null;
    const existing = imageSets.value[key];
    const prevMarks = existing ? cloneMarks(existing.marks) : [];
    const undoStack = existing ? [...existing.undoStack.slice(-29), prevMarks] : [prevMarks];
    const trimmed = note?.trim().slice(0, MAX_ATTACHMENT_NOTE_CHARS) || undefined;
    const mark: LocalImageMark = {
      id: `m-${nextMarkSeq++}`,
      number: (existing?.marks.length ?? 0) + 1,
      geometry: { ...geometry },
      ...(trimmed ? { note: trimmed } : {}),
    };
    imageSets.value = {
      ...imageSets.value,
      [key]: {
        target: { ...target },
        marks: [...(existing?.marks ?? []), mark],
        undoStack,
      },
    };
    activeMarkId.value = mark.id;
    return mark;
  }

  function updateImageMarkNote(target: AttachmentAnnotationTarget, markId: string, note: string): void {
    if (readonly) return;
    const key = targetKey(target);
    const set = imageSets.value[key];
    if (!set) return;
    const trimmed = note.trim().slice(0, MAX_ATTACHMENT_NOTE_CHARS);
    const updated = set.marks.map((m) =>
      m.id === markId ? { ...m, note: trimmed || undefined } : m,
    );
    imageSets.value = {
      ...imageSets.value,
      [key]: { ...set, marks: updated },
    };
  }

  function updateImageMarkGeometry(
    target: AttachmentAnnotationTarget,
    markId: string,
    geometry: ImageMarkGeometry,
  ): void {
    if (readonly || !isValidGeometry(geometry)) return;
    const key = targetKey(target);
    const set = imageSets.value[key];
    if (!set) return;
    const prevMarks = cloneMarks(set.marks);
    const updated = set.marks.map((m) =>
      m.id === markId ? { ...m, geometry: { ...geometry } } : m,
    );
    imageSets.value = {
      ...imageSets.value,
      [key]: {
        ...set,
        marks: updated,
        undoStack: [...set.undoStack.slice(-29), prevMarks],
      },
    };
  }

  function removeImageMark(target: AttachmentAnnotationTarget, markId: string): void {
    if (readonly) return;
    const key = targetKey(target);
    const set = imageSets.value[key];
    if (!set) return;
    const remaining = set.marks.filter((m) => m.id !== markId);
    if (remaining.length === set.marks.length) return;
    const prevMarks = cloneMarks(set.marks);
    const renumbered = renumberMarks(remaining);
    if (activeMarkId.value === markId) activeMarkId.value = null;
    if (renumbered.length === 0) {
      imageSets.value = {
        ...imageSets.value,
        [key]: {
          ...set,
          marks: [],
          undoStack: [...set.undoStack.slice(-29), prevMarks],
        },
      };
    } else {
      imageSets.value = {
        ...imageSets.value,
        [key]: {
          ...set,
          marks: renumbered,
          undoStack: [...set.undoStack.slice(-29), prevMarks],
        },
      };
    }
  }

  function undoImageMark(target: AttachmentAnnotationTarget): boolean {
    if (readonly) return false;
    const key = targetKey(target);
    const set = imageSets.value[key];
    if (!set || set.undoStack.length === 0) return false;
    const stack = [...set.undoStack];
    const previous = stack.pop()!;
    activeMarkId.value = null;
    imageSets.value = {
      ...imageSets.value,
      [key]: {
        ...set,
        marks: renumberMarks(previous),
        undoStack: stack,
      },
    };
    return true;
  }

  /** Prunes marks for a removed reply image and shifts subsequent indices down by 1. */
  function onReplyImageRemoved(questionIndex: number, removedIndex: number): void {
    const next: Record<string, LocalImageMarkSet> = {};
    for (const [key, set] of Object.entries(imageSets.value)) {
      if (set.target.kind !== "replyImage" || set.target.questionIndex !== questionIndex) {
        next[key] = set;
        continue;
      }
      const idx = set.target.imageIndex ?? -1;
      if (idx === removedIndex) continue;
      if (idx > removedIndex) {
        const shiftedTarget: AttachmentAnnotationTarget = {
          ...set.target,
          imageIndex: idx - 1,
        };
        next[targetKey(shiftedTarget)] = { ...set, target: shiftedTarget };
      } else {
        next[key] = set;
      }
    }
    imageSets.value = next;
  }

  /** Removes all reply-image annotations for a question (e.g. when clearing a note reply). */
  function clearReplyImagesForQuestion(questionIndex: number): void {
    const next: Record<string, LocalImageMarkSet> = {};
    for (const [key, set] of Object.entries(imageSets.value)) {
      if (set.target.kind === "replyImage" && set.target.questionIndex === questionIndex) {
        continue;
      }
      next[key] = set;
    }
    imageSets.value = next;
  }

  // ===== Rendered HTML annotations (docs/specs/html-annotations.md) =====

  function htmlEntriesForTarget(target: AttachmentAnnotationTarget | null): LocalHtmlAnnotationEntry[] {
    if (!target) return [];
    return htmlSets.value[targetKey(target)]?.entries ?? [];
  }

  function addHtmlEntry(
    target: AttachmentAnnotationTarget,
    payload: HtmlAnnotationKind,
    viewport?: HtmlViewport,
    note?: string,
  ): LocalHtmlAnnotationEntry | null {
    const key = targetKey(target);
    if (!canAddForKey(key)) return null;
    const trimmed = note?.trim().slice(0, MAX_ATTACHMENT_NOTE_CHARS) || undefined;
    if (payload.kind === "text" && (!payload.quote.trim() || !trimmed)) return null;
    const existing = htmlSets.value[key];
    const entry: LocalHtmlAnnotationEntry = {
      ...payload,
      id: `h-${nextHtmlSeq++}`,
      number: (existing?.entries.length ?? 0) + 1,
      ...(trimmed ? { note: trimmed } : {}),
    };
    htmlSets.value = {
      ...htmlSets.value,
      [key]: {
        target: { ...target },
        viewport: viewport ?? existing?.viewport,
        entries: [...(existing?.entries ?? []), entry],
      },
    };
    activeHtmlEntryId.value = entry.id;
    return entry;
  }

  function updateHtmlEntryNote(
    target: AttachmentAnnotationTarget,
    entryId: string,
    note: string,
  ): boolean {
    if (readonly) return false;
    const key = targetKey(target);
    const set = htmlSets.value[key];
    if (!set) return false;
    const existing = set.entries.find((e) => e.id === entryId);
    if (!existing) return false;
    const trimmed = note.trim().slice(0, MAX_ATTACHMENT_NOTE_CHARS);
    if (existing.kind === "text" && !trimmed) return false;
    htmlSets.value = {
      ...htmlSets.value,
      [key]: {
        ...set,
        entries: set.entries.map((e) =>
          e.id === entryId ? { ...e, note: trimmed || undefined } : e,
        ),
      },
    };
    return true;
  }

  function removeHtmlEntry(target: AttachmentAnnotationTarget, entryId: string): void {
    if (readonly) return;
    const key = targetKey(target);
    const set = htmlSets.value[key];
    if (!set) return;
    const remaining = set.entries.filter((e) => e.id !== entryId);
    if (remaining.length === set.entries.length) return;
    if (activeHtmlEntryId.value === entryId) activeHtmlEntryId.value = null;
    if (remaining.length === 0) {
      const next = { ...htmlSets.value };
      delete next[key];
      htmlSets.value = next;
    } else {
      htmlSets.value = {
        ...htmlSets.value,
        [key]: {
          ...set,
          entries: renumberMarks(remaining),
        },
      };
    }
  }

  function locateHtmlEntry(target: AttachmentAnnotationTarget, entryId: string): void {
    pendingLocate.value = {
      token: ++locateToken,
      target,
      targetKey: targetKey(target),
      kind: "html",
      viewMode: "rendered",
      htmlEntryId: entryId,
    };
    activeHtmlEntryId.value = entryId;
    options.onOpenTarget?.(target, "rendered");
  }

  // ===== Unified drawer & locate =====

  const drawerGroups = computed<DrawerAttachmentGroup[]>(() => {
    const map = new Map<string, DrawerAttachmentGroup>();
    for (const note of textNotes.value) {
      let group = map.get(`text:${note.targetKey}`);
      if (!group) {
        group = {
          key: `text:${note.targetKey}`,
          kind: "text",
          target: note.target,
          label: targetLabel(note.target),
          textNotes: [],
          imageMarks: [],
          htmlEntries: [],
        };
        map.set(`text:${note.targetKey}`, group);
      }
      group.textNotes.push(note);
    }
    for (const [key, set] of Object.entries(imageSets.value)) {
      if (set.marks.length === 0) continue;
      map.set(`image:${key}`, {
        key: `image:${key}`,
        kind: "image",
        target: set.target,
        label: targetLabel(set.target),
        textNotes: [],
        imageMarks: set.marks,
        htmlEntries: [],
      });
    }
    for (const [key, set] of Object.entries(htmlSets.value)) {
      if (set.entries.length === 0) continue;
      map.set(`html:${key}`, {
        key: `html:${key}`,
        kind: "html",
        target: set.target,
        label: targetLabel(set.target),
        textNotes: [],
        imageMarks: [],
        htmlEntries: set.entries,
      });
    }
    return Array.from(map.values());
  });

  function pulseMark(markId: string): void {
    clearTimeout(flashTimer);
    flashMarkId.value = markId;
    flashTimer = setTimeout(() => {
      if (flashMarkId.value === markId) flashMarkId.value = null;
    }, 1200);
  }

  function locateTextNote(noteId: number): void {
    const hit = textNotes.value.find((n) => n.id === noteId);
    if (!hit) return;
    pendingLocate.value = {
      token: ++locateToken,
      target: hit.target,
      targetKey: hit.targetKey,
      kind: "text",
      viewMode: hit.viewMode,
      noteId: hit.id,
      lineStart: hit.lineStart,
      quote: hit.quote,
    };
    options.onOpenTarget?.(hit.target, hit.viewMode);
  }

  function locateImageMark(target: AttachmentAnnotationTarget, markId: string): void {
    pendingLocate.value = {
      token: ++locateToken,
      target,
      targetKey: targetKey(target),
      kind: "image",
      markId,
    };
    options.onOpenTarget?.(target);
    pulseMark(markId);
  }

  function clearPendingLocate(token: number): void {
    if (pendingLocate.value?.token === token) {
      pendingLocate.value = null;
    }
  }

  // ===== Wire serialization & restoration =====

  function serialize(): AttachmentAnnotationGroup[] {
    const groups: AttachmentAnnotationGroup[] = [];
    const textByTarget = new Map<string, { target: AttachmentAnnotationTarget; entries: TextAttachmentEntry[] }>();
    for (const n of textNotes.value) {
      let bucket = textByTarget.get(n.targetKey);
      if (!bucket) {
        bucket = { target: n.target, entries: [] };
        textByTarget.set(n.targetKey, bucket);
      }
      bucket.entries.push({
        quote: n.quote,
        note: n.note,
        viewMode: n.viewMode,
        ...(n.lineStart !== undefined ? { lineStart: n.lineStart } : {}),
        ...(n.lineEnd !== undefined ? { lineEnd: n.lineEnd } : {}),
        ...(n.heading ? { heading: n.heading } : {}),
        ...(n.diffSide ? { diffSide: n.diffSide } : {}),
        ...(n.anchored && n.end > n.start ? { start: n.start, end: n.end } : {}),
      });
    }
    for (const bucket of textByTarget.values()) {
      if (bucket.entries.length > 0) {
        groups.push({ kind: "text", target: bucket.target, entries: bucket.entries });
      }
    }
    for (const set of Object.values(imageSets.value)) {
      if (set.marks.length === 0) continue;
      groups.push({
        kind: "image",
        target: set.target,
        marks: renumberMarks(set.marks).map((m) => ({
          number: m.number,
          geometry: { ...m.geometry },
          ...(m.note ? { note: m.note } : {}),
        })),
      });
    }
    for (const set of Object.values(htmlSets.value)) {
      if (set.entries.length === 0) continue;
      groups.push({
        kind: "html",
        target: set.target,
        ...(set.viewport ? { viewport: { ...set.viewport } } : {}),
        entries: renumberMarks(set.entries).map(({ id: _id, ...rest }) => rest),
      });
    }
    return groups;
  }

  function restoreFromGroups(groups?: ReadonlyArray<AttachmentAnnotationGroup> | null): number {
    if (!groups?.length) return 0;
    let added = 0;
    const nextText = [...textNotes.value];
    const nextImages: Record<string, LocalImageMarkSet> = { ...imageSets.value };
    const nextHtml: Record<string, LocalHtmlAnnotationSet> = { ...htmlSets.value };
    for (const group of groups) {
      const key = targetKey(group.target);
      if (group.kind === "text") {
        for (const entry of group.entries) {
          if (!entry.quote.trim() || !entry.note.trim()) continue;
          nextText.push({
            id: nextTextId++,
            target: { ...group.target },
            targetKey: key,
            viewMode: entry.viewMode ?? "rendered",
            quote: entry.quote,
            note: entry.note,
            lineStart: entry.lineStart,
            lineEnd: entry.lineEnd,
            heading: entry.heading,
            diffSide: entry.diffSide,
            start: entry.start ?? 0,
            end: entry.end ?? 0,
            anchored: true,
          });
          added++;
        }
      } else if (group.kind === "image" && group.marks.length > 0) {
        const marks: LocalImageMark[] = renumberMarks(group.marks).map((m) => ({
          id: `m-${nextMarkSeq++}`,
          number: m.number,
          geometry: { ...m.geometry },
          ...(m.note ? { note: m.note } : {}),
        }));
        nextImages[key] = {
          target: { ...group.target },
          marks,
          undoStack: [],
        };
        added += marks.length;
      } else if (group.kind === "html" && group.entries.length > 0) {
        const entries: LocalHtmlAnnotationEntry[] = renumberMarks(group.entries).map((e) => ({
          ...e,
          id: `h-${nextHtmlSeq++}`,
        }));
        nextHtml[key] = {
          target: { ...group.target },
          viewport: group.viewport ? { ...group.viewport } : undefined,
          entries,
        };
        added += entries.length;
      }
    }
    textNotes.value = nextText;
    imageSets.value = nextImages;
    htmlSets.value = nextHtml;
    return added;
  }

  function reset(): void {
    clearTimeout(flashTimer);
    textNotes.value = [];
    imageSets.value = {};
    htmlSets.value = {};
    activeTool.value = "browse";
    activeHtmlTool.value = "browse";
    activeMarkId.value = null;
    activeHtmlEntryId.value = null;
    flashMarkId.value = null;
    pendingLocate.value = null;
  }

  return {
    readonly,
    enabled: options.enabled,
    textNotes,
    imageSets,
    htmlSets,
    activeTool,
    activeHtmlTool,
    activeMarkId,
    activeHtmlEntryId,
    flashMarkId,
    pendingLocate,
    attachmentAnnotationCount,
    hasAttachmentAnnotations,
    drawerGroups,
    countForKey,
    countForAttachment,
    countForReplyImage,
    countForInlineHtml,
    canAddForKey,
    textNotesFor,
    addTextNote,
    updateTextNote,
    removeTextNote,
    marksForTarget,
    canUndoForTarget,
    addImageMark,
    updateImageMarkNote,
    updateImageMarkGeometry,
    removeImageMark,
    undoImageMark,
    onReplyImageRemoved,
    clearReplyImagesForQuestion,
    htmlEntriesForTarget,
    addHtmlEntry,
    updateHtmlEntryNote,
    removeHtmlEntry,
    locateHtmlEntry,
    locateTextNote,
    locateImageMark,
    clearPendingLocate,
    pulseMark,
    serialize,
    restoreFromGroups,
    reset,
  };
}

export type AttachmentAnnotationsController = ReturnType<typeof useAttachmentAnnotations>;
