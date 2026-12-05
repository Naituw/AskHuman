// Find over one request's own text (spec docs/specs/popup-find.md): this builds the request's segments, and a
// single-participant session (useFindSession) runs the bar, highlights and next/previous over them.
import { computed, shallowRef, type Ref } from "vue";
import type { ConfirmRequest, FileAttachment, OptionItem, Question } from "../../lib/types";
import { optionDisplayText } from "./optionDisplay";
import type { AttachmentFindAdapter } from "./attachmentFind";
import { useFindSession, type FindParticipant, type FindSegment } from "./useFindSession";

export type { FindMatch, FindSegment } from "./useFindSession";

type PopupFindDeps = {
  contentRef: Ref<HTMLElement | null>;
  isConfirm: Ref<boolean>;
  confirmRequest: Ref<ConfirmRequest | null>;
  messageText: Ref<string>;
  viewSource: Ref<boolean>;
  attachments: Ref<FileAttachment[]>;
  questions: Ref<Question[]>;
  /** The lone question is shown as the Message (files attached, no Message text): its text comes before the files. */
  questionAsMessage?: Readonly<Ref<boolean>>;
  /** The todo options are the project's live queue (What's next, a Stop confirmation): drawn without the display prefix. */
  liveTodoOptions: Ref<boolean>;
  todoPrefix: Ref<string>;
  /** Confirm choice rows as currently displayed (label + description). */
  confirmChoiceTexts: Ref<string[]>;
  confirmTitle: Ref<string>;
  confirmSummary: Ref<string>;
  confirmToolName: Ref<string>;
  confirmBodyText: Ref<string>;
  currentQ: Ref<number>;
  verticalMode: Ref<boolean>;
  /** Reveal a question without focusing the answer composer (find navigation). */
  revealQuestion: (index: number) => void | Promise<void>;
  previewOpen?: Readonly<Ref<boolean>>;
  previewKey?: Readonly<Ref<string | null>>;
  active?: Readonly<Ref<boolean>>;
  /** Names this request's text on a note group page, where several cards share one page: `data-find-seg` ids carry it. */
  prefix?: Readonly<Ref<string>>;
};

type PopupFindParticipant = Omit<PopupFindDeps, "contentRef" | "active">;

export function createFindParticipant(id: string, deps: PopupFindParticipant): FindParticipant {
  const prefix = deps.prefix ?? shallowRef("");
  return {
    id,
    prefix,
    segments: prefix => buildOwnSegments(deps).map(seg => ({ ...seg, id: prefix + seg.id, localId: seg.id })),
    // Scroll-spy changes the current question in vertical mode without changing the searchable DOM.
    revision: computed(() => [
      deps.messageText.value,
      deps.viewSource.value,
      deps.verticalMode.value ? -1 : deps.currentQ.value,
      deps.verticalMode.value,
      deps.isConfirm.value,
      deps.confirmBodyText.value,
      deps.confirmChoiceTexts.value.join("\0"),
      deps.questions.value.length,
    ] as const),
    reveal: index => {
      if (deps.currentQ.value !== index || deps.verticalMode.value) return deps.revealQuestion(index);
    },
    previewOpen: deps.previewOpen,
    previewKey: deps.previewKey,
  };
}

export function usePopupFind(deps: PopupFindDeps) {
  const participant = createFindParticipant("", deps);
  const session = useFindSession({ ...deps, participants: shallowRef([participant]) });
  return {
    ...session,
    registerAttachmentFind: (adapter: AttachmentFindAdapter | null) => session.registerAttachmentFind(participant.id, adapter),
    segmentsFor: (prefix: string): FindSegment[] => participant.segments(prefix).map(({ id, text, qIndex }) => ({ id, text, qIndex })),
  };
}

function buildOwnSegments(deps: PopupFindParticipant): FindSegment[] {
  const segs: FindSegment[] = [];
  if (deps.isConfirm.value) {
    const cr = deps.confirmRequest.value;
    if (!cr) return segs;
    if (deps.confirmTitle.value.trim()) {
      segs.push({
        id: "confirm-title",
        text: deps.confirmTitle.value,
        qIndex: null,
      });
    }
    if (deps.confirmSummary.value.trim()) {
      segs.push({
        id: "confirm-summary",
        text: deps.confirmSummary.value,
        qIndex: null,
      });
    }
    if (deps.confirmToolName.value.trim()) {
      segs.push({
        id: "confirm-tool",
        text: deps.confirmToolName.value,
        qIndex: null,
      });
    }
    if (deps.confirmBodyText.value.trim()) {
      segs.push({
        id: "confirm-body",
        text: deps.confirmBodyText.value,
        qIndex: null,
      });
    }
    deps.confirmChoiceTexts.value.forEach((text, i) => {
      if (text.trim()) {
        segs.push({ id: `confirm-choice-${i}`, text, qIndex: null });
      }
    });
    return segs;
  }

  const msg = deps.messageText.value;
  if (msg) segs.push({ id: "message", text: msg, qIndex: null });

  // Matches are visited in reading order, so a question that stands in for the Message is read before the files.
  const lead = deps.questionAsMessage?.value ? deps.questions.value[0] : undefined;
  if (lead?.message) segs.push({ id: "q-0-msg", text: lead.message, qIndex: 0 });

  deps.attachments.value.forEach((a, i) => {
    if (a.name) segs.push({ id: `att-${i}`, text: a.name, qIndex: null });
  });

  const live = deps.liveTodoOptions.value;
  const prefix = deps.todoPrefix.value;
  deps.questions.value.forEach((q, qi) => {
    if (q.message && !(lead && qi === 0)) {
      segs.push({ id: `q-${qi}-msg`, text: q.message, qIndex: qi });
    }
    q.predefinedOptions.forEach((opt: OptionItem, oi: number) => {
      const text = optionDisplayText(opt, live, prefix);
      if (text) {
        segs.push({ id: `q-${qi}-opt-${oi}`, text, qIndex: qi });
      }
    });
  });
  return segs;
}
