import type { Ref } from "vue";
import type {
  AskRequest,
  AttachmentAnnotationGroup,
  ConfirmRequest,
  DraftSave,
  ImageAttachment,
  Question,
  QuestionAnswer,
  ReloadCardSnapshot,
  UserAnnotation,
} from "../../lib/types";
import type { ArmedDirective } from "./useQuickReply";

interface UsePopupSnapshotsDeps {
  request: Readonly<Ref<AskRequest | null>>;
  isConfirm: Readonly<Ref<boolean>>;
  confirmRequest: Readonly<Ref<ConfirmRequest | null>>;
  questions: Readonly<Ref<Question[]>>;
  chosenByQ: Readonly<Ref<string[][]>>;
  inputByQ: Readonly<Ref<string[]>>;
  imagesByQ: Readonly<Ref<ImageAttachment[][]>>;
  replyFilesByQ: Readonly<Ref<{ path: string; name: string }[][]>>;
  current: Readonly<Ref<number>>;
  todoChosenIds: Readonly<Ref<string[]>>;
  armedDirective: Readonly<Ref<ArmedDirective | null>>;
  confirmChoiceIndex: Readonly<Ref<number | null>>;
  initialConfirmChoice: Readonly<Ref<number | null>>;
  confirmVariantLevel: Readonly<Ref<number>>;
  confirmComment: Readonly<Ref<string>>;
  commitAnnotationDraft: () => void;
  annotationPayload: () => UserAnnotation[];
  serializeAttachmentAnnotations: () => AttachmentAnnotationGroup[];
}

export function usePopupSnapshots(deps: UsePopupSnapshotsDeps) {
  const {
    request,
    isConfirm,
    confirmRequest,
    questions,
    chosenByQ,
    inputByQ,
    imagesByQ,
    replyFilesByQ,
    current,
    todoChosenIds,
    armedDirective,
    confirmChoiceIndex,
    initialConfirmChoice,
    confirmVariantLevel,
    confirmComment,
    commitAnnotationDraft,
    annotationPayload,
    serializeAttachmentAnnotations,
  } = deps;

  function collectRawAnswers(): QuestionAnswer[] {
    return questions.value.map((q, i) => ({
      selectedOptions: q.predefinedOptions
        .map((o) => o.text)
        .filter((o) => (chosenByQ.value[i] ?? []).includes(o)),
      userInput: inputByQ.value[i] ?? "",
      images: imagesByQ.value[i] ?? [],
      files: (replyFilesByQ.value[i] ?? []).map((f) => f.path),
    }));
  }

  /**
   * What this form holds that is worth keeping when its caller goes away (docs/specs/popup-draft-on-cancel.md D2): each
   * question's chosen options, text, pictures and reply files, and the notes on the text. Not the todos picked in the
   * todo area, the quick-reply directive or a confirmation's comment. A note still being typed is kept the way a send
   * keeps it. Null when there is nothing, so the host writes nothing.
   *
   * Reads, and never sends: the request has no one to send to, and the form may be mid-send when its caller leaves.
   */
  function collectDraft(): DraftSave | null {
    if (isConfirm.value || !request.value) return null;
    commitAnnotationDraft();
    const notes = annotationPayload();
    const attNotes = serializeAttachmentAnnotations();
    const answers = collectRawAnswers();
    const typed = answers.some(
      (a) => a.selectedOptions.length > 0 || a.userInput.trim() !== "" || a.images.length > 0 || a.files.length > 0,
    );
    if (!typed && notes.length === 0 && attNotes.length === 0) return null;
    return {
      answers,
      ...(notes.length > 0 ? { annotations: notes } : {}),
      ...(attNotes.length > 0 ? { attachmentAnnotations: attNotes } : {}),
    };
  }

  /**
   * Collect complete in-progress card state for an explicit Popup Host reload handoff. Unlike
   * `collectDraft`, this includes confirm cards, selected todos, current question index, and
   * armed directives, and never depends on `session_key`.
   */
  function collectReloadState(): ReloadCardSnapshot | null {
    if (isConfirm.value && confirmRequest.value) {
      const changed =
        confirmComment.value !== "" ||
        confirmChoiceIndex.value !== initialConfirmChoice.value ||
        confirmVariantLevel.value > 0;
      if (!changed) return null;
      return {
        kind: "confirm",
        state: {
          choiceIndex: confirmChoiceIndex.value,
          variantLevel: confirmVariantLevel.value,
          comment: confirmComment.value,
        },
      };
    }
    if (!request.value) return null;
    commitAnnotationDraft();
    const notes = annotationPayload();
    const attNotes = serializeAttachmentAnnotations();
    const answers = collectRawAnswers();
    const directive = armedDirective.value
      ? {
          kind: armedDirective.value.kind,
          scope: armedDirective.value.scope,
          ...(armedDirective.value.note ? { note: armedDirective.value.note } : {}),
        }
      : undefined;
    const hasContent =
      answers.some(
        (a) =>
          a.selectedOptions.length > 0 ||
          a.userInput !== "" ||
          a.images.length > 0 ||
          a.files.length > 0,
      ) ||
      notes.length > 0 ||
      attNotes.length > 0 ||
      current.value > 0 ||
      todoChosenIds.value.length > 0 ||
      !!directive;
    if (!hasContent) return null;
    return {
      kind: "ask",
      state: {
        answers,
        ...(notes.length > 0 ? { annotations: notes } : {}),
        ...(attNotes.length > 0 ? { attachmentAnnotations: attNotes } : {}),
        ...(current.value > 0 ? { currentQuestion: current.value } : {}),
        ...(todoChosenIds.value.length > 0 ? { todoChosenIds: [...todoChosenIds.value] } : {}),
        ...(directive ? { directive } : {}),
      },
    };
  }

  return { collectDraft, collectReloadState };
}
