import { computed, type Ref } from "vue";
import type { Composer } from "vue-i18n";
import type { AskRequest, FileAttachment, Question } from "../../lib/types";

interface UsePopupHeaderDeps {
  request: Readonly<Ref<AskRequest | null>>;
  questions: Readonly<Ref<Question[]>>;
  isConfirm: Readonly<Ref<boolean>>;
  whatsNext: Readonly<Ref<boolean>>;
  isMulti: Readonly<Ref<boolean>>;
  current: Readonly<Ref<number>>;
  total: Readonly<Ref<number>>;
  sourceName: Readonly<Ref<string>>;
  agentKind: Readonly<Ref<string>>;
  createdAtMs: Readonly<Ref<number>>;
  nowMs: Readonly<Ref<number>>;
  t: Composer["t"];
}

export function usePopupHeader(deps: UsePopupHeaderDeps) {
  const {
    request,
    questions,
    isConfirm,
    whatsNext,
    isMulti,
    current,
    total,
    sourceName,
    agentKind,
    createdAtMs,
    nowMs,
    t,
  } = deps;

  // Use the raw agent kind when no localized label exists.
  const agentLabel = computed(() => {
    const k = agentKind.value;
    if (!k) return "";
    const label = t(`agents.kind.${k}`);
    return label === `agents.kind.${k}` ? k : label;
  });

  // Message attachments stay visible across questions.
  const attachments = computed<FileAttachment[]>(
    () => request.value?.message.files ?? []
  );

  // Without -q, the first argument becomes the question and the message text is empty.
  const messageText = computed(() => request.value?.message.text ?? "");
  const showDescription = computed(
    () => messageText.value.trim() !== "" || attachments.value.length > 0
  );
  // A lone question with no Message text is the body of the request, so with files attached the popup shows it as the
  // Message: its text first, the files right after it, no "Question" subheading, and only the options and the answer
  // box below (docs/specs/message-annotations.md D20, 2026-11-16). Without files nothing moves: the question already is
  // the first thing on the page. Several questions, What's next and confirm cards keep the layout they have.
  const questionAsMessage = computed(
    () =>
      !isConfirm.value &&
      !whatsNext.value &&
      questions.value.length === 1 &&
      messageText.value.trim() === "" &&
      attachments.value.length > 0 &&
      !!questions.value[0].message?.trim()
  );
  const hasMessageArea = computed(() => showDescription.value || isMulti.value);
  const showQuestionHeader = computed(
    () => (showDescription.value && !questionAsMessage.value) || isMulti.value
  );
  // Keep "the Loop" in English and localize custom sources as in i18n::source_header.
  const DEFAULT_SOURCE_NAME = "the Loop";
  const headerTitle = computed(() => {
    const key = hasMessageArea.value ? "popup.messageFrom" : "popup.questionFrom";
    const named = { source: sourceName.value };
    return sourceName.value === DEFAULT_SOURCE_NAME
      ? t(key, named, { locale: "en" })
      : t(key, named);
  });
  // The backend may use the agent name as the default source. For MCP, the agent
  // can resolve later while the source still reads "the Loop".
  const agentInline = computed(
    () =>
      (!!agentLabel.value &&
        (sourceName.value === DEFAULT_SOURCE_NAME ||
          sourceName.value === agentLabel.value)) ||
      (!agentLabel.value && !!sourceName.value)
  );
  // Split the English title at the source slot so the badges appear at the end.
  const SOURCE_SLOT = "\u0000";
  const headerParts = computed(() => {
    const key = hasMessageArea.value ? "popup.messageFrom" : "popup.questionFrom";
    const full = t(key, { source: SOURCE_SLOT }, { locale: "en" });
    const idx = full.indexOf(SOURCE_SLOT);
    if (idx < 0) return { prefix: full, suffix: "" };
    // The .brand flex gap supplies the spacing around the badges.
    return {
      prefix: full.slice(0, idx).trimEnd(),
      suffix: full.slice(idx + SOURCE_SLOT.length).trimStart(),
    };
  });
  const headerPrefix = computed(() =>
    agentInline.value ? headerParts.value.prefix : headerTitle.value
  );
  const headerSuffix = computed(() =>
    agentInline.value ? headerParts.value.suffix : ""
  );

  const popupTimeRel = computed(() => {
    const created = createdAtMs.value;
    if (!created) return "";
    const diff = Math.max(0, Math.floor((nowMs.value - created) / 1000));
    if (diff < 5) return t("popup.time.justNow");
    if (diff < 60) return t("popup.time.secondsAgo", { n: diff });
    const min = Math.floor(diff / 60);
    if (min < 60) return t("popup.time.minutesAgo", { n: min });
    const hr = Math.floor(min / 60);
    if (hr < 24) return t("popup.time.hoursAgo", { n: hr });
    // After a day, use the system date and time format.
    return new Date(created).toLocaleString();
  });
  const popupTimeAbs = computed(() =>
    createdAtMs.value ? new Date(createdAtMs.value).toLocaleString() : ""
  );
  const questionHeaderLabel = computed(() =>
    isMulti.value
      ? t("popup.question.indexed", { i: current.value + 1, n: total.value })
      : t("popup.question.single")
  );

  return {
    agentLabel,
    attachments,
    messageText,
    showDescription,
    questionAsMessage,
    showQuestionHeader,
    agentInline,
    headerPrefix,
    headerSuffix,
    popupTimeRel,
    popupTimeAbs,
    questionHeaderLabel,
  };
}
