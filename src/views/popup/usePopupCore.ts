import { inboxDropPoint } from "./inboxCoordinates";
import { acquireSharedClock } from "./sharedClock";
// 弹窗核心域：请求/确认状态、按题作答、纵向/顺序导航、键盘快捷键、初始化与生命周期。
// 语音 / 附件 / 自更新三个子域拆在 useSpeech / useAttachments / useUpdateState，由此处接线。
// 各 UI 区块子组件经 providePopupContext 注入本上下文（见 context.ts）。
import { computed, nextTick, onBeforeUnmount, onMounted, ref, shallowRef, watch, type Ref } from "vue";
import type { NativePreviewDispatch } from "./useNativeAttachmentPreview";
import type { CompletionFeedback } from "./inboxTransition";
import { useI18n } from "vue-i18n";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import { listen as listenEvent, type Event as TauriEvent, type UnlistenFn } from "@tauri-apps/api/event";
import {
  popupInit,
  enrichPermissionDiff,
  submitPopup,
  submitConfirmAction,
  confirmPopupReady,
  cancelPopup,
  openSettings,
  openAgentConsole,
  openConsoleTarget,
  openHistory,
  openTodos,
  openPath,
  popupDropLog,
  popupDropReadImage,
  focusAgentTerminal,
  popupAgentTerminal,
  popupAgentResolved,
  popupShowWindow,
  popupSetupHint,
  popupSetupHintDismiss,
  openSetup,
  todosList,
  agentMentionList,
  popupRemoteDismiss,
  popupRemoteRetryBody,
  popupRemoteTodosGet,
  popupRemoteTodosOpen,
  popupRemoteTodosProject,
  popupReloadDraftTake,
} from "../../lib/ipc";
import { isFocusableTerminal } from "../../lib/terminals";
import {
  isMac,
  isWindows,
  primaryModifierPressed,
  primaryShortcutLabel,
} from "../../lib/platform";
import { matchShortcut } from "../../lib/shortcut";
import { applyLanguage, ensureLocaleReady, isLocaleReady, preloadLocale } from "../../i18n";
import { renderMarkdown, handleCodeCopyClick } from "../../lib/markdown";
import { handleMarkdownLinkClick } from "../../lib/markdownLinks";
import { htmlPreviewOf } from "../../lib/wideBlocks";
import { applyTheme, fileToDataUrl } from "../../lib/theme";
import { mark as perfMarkFe, enable as perfEnableFe } from "../../lib/perf";
import type {
  AskRequest,
  ConfirmChoice,
  ConfirmRequest,
  DraftSave,
  DropLogTarget,
  FileAttachment,
  ImageAttachment,
  RemoteOrigin,
  NoteReplyMode,
  PopupInit,
  PushedAgent,
  PermissionDiffModel,
  PermissionEditIntent,
  Question,
  ReloadCardSnapshot,
  QuestionAnswer,
  SetupHint,
  ThemeMode,
  TodoEntry,
} from "../../lib/types";
import type { PreviewDelegate } from "./useAttachmentPreview";
import {
  addedCount,
  createDragLog,
  describeIgnored,
  describeResult,
  emptyResult,
  failureFrom,
  fileName,
  NOTICE_MS,
  resultLog,
  type DropNotice,
  type DropResult,
  type DropWords,
} from "./dropFeedback";
import { useSpeech } from "./useSpeech";
import { useAttachments } from "./useAttachments";
import { usePopupSessionHistory } from "./usePopupSessionHistory";
import { useUpdateState } from "./useUpdateState";
import { createFindParticipant, usePopupFind } from "./usePopupFind";
import type { AttachmentFindAdapter } from "./attachmentFind";
import type { NoteFindMember } from "./noteVisitFind";
import { dispatchNestedFileDrop } from "../../lib/useFileDropZone";
import { dropPoints } from "./inboxDrop";
import { useTodoActions } from "./useTodoActions";
import { useQuickReply, type ArmedDirective } from "./useQuickReply";
import { useAnnotations, type AnnotationTarget } from "./useAnnotations";
import { useAttachmentAnnotations } from "./useAttachmentAnnotations";
import { useDraftLoad } from "./useDraftLoad";
import { noteAcknowledgement } from "./noteAcknowledgement";
import { discardedSelections, type DiscardSummary } from "./mixedPageCancel";
import { memberFindPrefix, noteMemberOf, type PageMemberLink, type SendIntent, type SubmitResult } from "./pageMemberLink";
import { noteCardTime, noteExcerpt } from "./noteCardText";
import { todoPanelOwnsKey } from "./todoPanelKeys";
import { todoLink } from "../../lib/todoRefs";
import { useTodoMention } from "./useTodoMention";
import {
  canComposerDock,
  composerHomeVisibleRatio,
  DEFAULT_DOCKED_TEXTAREA_MAX_HEIGHT,
  isComposerHomeFullyVisible,
  newComposerDockTargetId,
  projectedDockedComposerHomeHeight,
  resolveActionQuestionIndex,
  resolveComposerDocked,
  shouldApplyScrollSpy,
  shouldDeactivateOffscreenComposer,
  shouldRevealQuestionBeforeCmdEnter,
  type ComposerDockGeometry,
} from "./composerDock";
import {
  LIVE_TODO_COLLAPSED_COUNT,
  refreshWhatsNextTodos,
  selectedWhatsNextTodos,
  type LiveTodoLayout,
} from "./whatsNextTodos";
import {
  inputMayShrinkTextarea,
  resizeTextareaToContent,
  settleTextareaHeightAfterBlur,
} from "./textareaAutosize";

export interface InboxLayout {
  revision: number; sidebarWidth: number; mainWidth: number; mainHeight: number;
  previewWidth: number; limited: boolean;
  /**
   * The preview is a drawer over the window's right edge: `previewWidth` is the drawer's width and `mainWidth` stays the
   * answer's whole column. The area left of it, Sidebar included, is the scrim that closes it.
   */
  overlay?: boolean;
  frame: { width: number; height: number };
  canvas?: { left: number; width: number; height: number; frozen: boolean } | null;
  /** The window is the small mini-list window; the widths above still describe the expanded layout. */
  collapsed?: boolean;
  /** The Sidebar width the layout has, or would get if one appeared (a single request has none yet). */
  sidebarPreferred?: number;
  /** Native declined a responsive reuse attempt because the live window needs a real layout transaction. */
  needsPin?: boolean;
}
/**
 * What a request lends the window's drop controller (useInboxDrop). The controller owns the native drag events of the
 * whole window, so that one drag can reach any request; it hands the files to the receiver of the request they landed on.
 */
export interface DropReceiver {
  /** The question the request is on: where files go that are not aimed at a card. */
  currentQuestion: () => number;
  /**
   * One of this request's own attachments is being dragged out of the window. The controller lets that drag reach the
   * other requests (R17), but never this one: its files are no drop coming in.
   */
  draggingOut: () => boolean;
  /** That drag ended in the window (dropped on a request or turned away), so the attachment is no longer on its way out. */
  endDragOut: () => void;
  /**
   * Attach the files to a question (in the vertical layout it also becomes the current one). Resolves to what became
   * of them, so that the page can tell the user (dropFeedback.ts).
   */
  acceptDrop: (paths: string[], question: number) => Promise<DropResult>;
}
/** The resolved question and whether the controller is aiming at the card itself. */
export interface DropAim { question: number; card: boolean }
export interface PopupScope {
  remote?: Readonly<Ref<boolean>>;
  layout?: Readonly<Ref<InboxLayout | null>>;
  pin?: Ref<boolean | null>;
  /**
   * Set by a page that routes dropped files itself: the request then neither listens for the window's drag events nor
   * aims on its own (a standalone popup does both). Called with the receiver once it exists, and with null when it goes.
   */
  dropReceiver?: (receiver: DropReceiver | null) => void;
  dropAim?: Readonly<Ref<DropAim | null>>;
  nativePreviewSync?: (sync: (() => Promise<void>) | null) => void;
  nativePreviewBlocked?: Readonly<Ref<boolean>>;
  dispatchNativePreview?: NativePreviewDispatch;
  mayCancelPreviewRead?: () => boolean;
  completion?: Readonly<Ref<CompletionFeedback | null>>;
  /** This request is marked "answer later" (R1): a display mark that never cancels or answers it. */
  secondary?: Readonly<Ref<boolean>>;
  /** Mark / unmark this request "answer later". The page decides what the window does next. */
  markLater?: () => void;
  unmarkLater?: () => void;
  /** Back to the small window. Offered while nothing is left to answer (a peek); never changes a mark. */
  shrinkWindow?: () => void;
  restoreFocus?: (restore: (() => void) | null) => void;
  /**
   * The form hands the page a way to read what it holds, and takes it back when it goes (spec popup-draft-on-cancel D5).
   * The page reads it when the request ends because its caller went away, while the form still exists.
   */
  draftReader?: (reader: (() => DraftSave | null) | null) => void;
  /** Full in-progress card snapshot for lossless Popup Host reload (asks, notes, and confirms). */
  reloadReader?: (reader: (() => ReloadCardSnapshot | null) | null) => void;
  /** True when the Popup Host booted from a reload handoff and may hold request-scoped drafts. */
  reloaded?: Readonly<Ref<boolean>>;
  updateNoteReplyMode?: (mode: NoteReplyMode) => void;
  failed?: (error: string) => void;
  sending?: () => void;
  /**
   * Present while the note groups are enabled: how this request relates to the note group page (docs/specs/agent-note-groups.md).
   * On that page every member's card is live, so `active` is true for them all, and the representative handles the window's input.
   */
  group?: PageMemberLink;
  groupKind?: "note" | "ask";
  batchError?: Readonly<Ref<string | undefined>>;
  mixedPageSending?: Readonly<Ref<boolean>>;
  clearBatchError?: () => void;
  pageCancelCovered?: Readonly<Ref<boolean>>;
  pageCancelError?: Readonly<Ref<string | undefined>>;
  canCancelPage?: () => boolean;
  cancelPage?: () => void;
  noteFind?: NoteFindMember;
  requestId: string;
  active: Readonly<Ref<boolean>>;
  /** The inbox visit delegates its window events to this member. */
  windowInput?: Readonly<Ref<boolean>>;
  blocked: Readonly<Ref<boolean>>;
  ready: (id: string) => void;
  close: () => void;
  draft: (id: string, hasDraft: boolean) => void;
  preview: PreviewDelegate;
}

export function usePopupCore(scope?: PopupScope) {
  const popupActive = computed(() => !scope || scope.active.value);
  const pageCancelCovered = computed(() => scope?.pageCancelCovered?.value === true);
  const ordinaryInput = () => popupActive.value && !scope?.blocked.value;
  const acceptsInput = () => ordinaryInput() && !pageCancelCovered.value;
  const acceptsWindowInput = () => acceptsInput() && (scope?.windowInput?.value ?? true);
  const noteUnavailable = Symbol("note unavailable");
  const submissionError = ref<string | typeof noteUnavailable | null>(null);
  let disposed = false;
  async function listen<T = unknown>(event: string, handler: (event: TauriEvent<T>) => void): Promise<UnlistenFn> {
    const off = await listenEvent<T>(event, handler);
    if (disposed) { off(); return () => {}; }
    return off;
  }
  const { t } = useI18n();

  // Localized labels for the markdown code-block copy button. Referencing t()
  // inside a computed keeps the rendered markdown reactive to language changes.
  const codeCopyLabels = computed(() => ({
    copyLabel: t("common.copyCode"),
    copiedLabel: t("common.copied"),
  }));

  const request = ref<AskRequest | null>(null);
  const isNote = computed(() => request.value?.async === true);
  const isAwayReport = computed(() => isNote.value && request.value?.awayReport === true);
  const noteReplyMode = computed(() => request.value?.replyMode ?? "off");
  const noteReplyDisabled = computed(() => isNote.value && noteReplyMode.value === "off");
  // Strict questions do not render an answer composer.
  const selectOnly = computed(() => !isNote.value && (request.value?.selectOnly ?? false));
  const canDictate = computed(() => !selectOnly.value && !noteReplyDisabled.value);
  const showWakeConfirm = ref(false);
  function updateNoteReplyMode(mode: NoteReplyMode) {
    if (!request.value?.async) return;
    request.value.replyMode = mode;
    if (mode !== "off" && submissionError.value === noteUnavailable) submissionError.value = null;
    scope?.updateNoteReplyMode?.(mode);
  }
  function dismissWakeConfirm() {
    showWakeConfirm.value = false;
  }
  const confirmRequest = ref<ConfirmRequest | null>(null);
  const isConfirm = computed(() => confirmRequest.value !== null);
  const confirmChoiceIndex = ref<number | null>(null);
  const initialConfirmChoice = ref<number | null>(null);
  const confirmComment = ref("");
  const permissionEdit = ref<PermissionEditIntent | null>(null);
  const permissionDiff = ref<PermissionDiffModel | null>(null);
  const permissionDiffLoading = ref(false);
  const showConfirmCloseWarning = ref(false);
  const loadError = ref<string | null>(null);

  // 视图态：false=Markdown 预览（默认），true=源码（原始文本）。作用于整篇（message + 所有问题）。
  const viewSource = ref(false);
  // 复制 message 反馈（短暂显示对勾）。
  const copiedMessage = ref(false);
  let copiedTimer: number | undefined;

  async function copyMessage() {
    try {
      await navigator.clipboard.writeText(messageText.value);
    } catch {
      /* 剪贴板不可用：静默忽略 */
    }
    copiedMessage.value = true;
    if (copiedTimer) window.clearTimeout(copiedTimer);
    copiedTimer = window.setTimeout(() => (copiedMessage.value = false), 1500);
  }

  // 当前展示的问题索引（0 始）。
  const current = ref(0);

  // 按题保存的作答状态（长度与问题数一致）。
  const chosenByQ = ref<string[][]>([]);
  const inputByQ = ref<string[]>([]);
  const imagesByQ = ref<ImageAttachment[][]>([]);
  const replyFilesByQ = ref<{ path: string; name: string }[][]>([]);
  // 每题是否已被「查看过」。
  const visited = ref<boolean[]>([]);

  const submitting = ref(false);
  // Pictures being read (a paste, a pick, a drop) are not in the answer until they have been read, so a send in that gap
  // would go out without them, and a note's "Received" would go out as a bare acknowledgement. Send waits for the reads.
  const picturesReading = ref(0);
  const picturesPending = computed(() => picturesReading.value > 0);
  async function readingPictures<T>(read: () => Promise<T>): Promise<T> {
    picturesReading.value++;
    try {
      return await read();
    } finally {
      picturesReading.value--;
    }
  }
  /** A quick-reply directive waiting for Send (docs/specs/special-replies.md D19); see useQuickReply. */
  const armedDirective = ref<ArmedDirective | null>(null);
  /** Submit shortcut: cmdEnter (default) or enter. From popup_init / settings-updated. */
  const popupSubmitKey = ref<"cmdEnter" | "enter">("cmdEnter");
  const submitWithBareEnter = computed(() => popupSubmitKey.value === "enter");
  // Textarea refs are registered by question index.
  const inputRefs = ref<(HTMLTextAreaElement | null)[]>([]);
  function setInputRef(el: HTMLTextAreaElement | null, i: number) {
    inputRefs.value[i] = el;
  }
  const fileRef = ref<HTMLInputElement | null>(null);
  // 多问题纵向列表：滚动容器（IntersectionObserver root）+ 每题卡片 + 每题底部哨兵 + 每题缩略图容器。
  const contentRef = ref<HTMLElement | null>(null);
  const onGroupPage = computed(() => scope?.group?.onPage.value === true);
  const noteOnGroupPage = computed(() => scope?.group?.onNotePage.value === true);
  const findPrefix = computed(() => onGroupPage.value ? memberFindPrefix(scope!.requestId) : "");
  /** The wake confirmation is up: this note's own, or its page's, which stands over every card. */
  const wakeAsked = computed(() => showWakeConfirm.value || (noteOnGroupPage.value && scope!.group!.wakeOpen.value));
  const cardRefs = ref<(HTMLElement | null)[]>([]);
  const sequentialAnswerRef = shallowRef<HTMLElement | null>(null);
  function setCardRef(el: HTMLElement | null, i: number, previous: HTMLElement | undefined) {
    if (el || cardRefs.value[i] === previous) cardRefs.value[i] = el;
  }
  const sentinelRefs = ref<(HTMLElement | null)[]>([]);
  function setSentinelRef(el: HTMLElement | null, i: number, previous: HTMLElement | undefined) {
    if (el || sentinelRefs.value[i] === previous) sentinelRefs.value[i] = el;
  }
  const thumbsRefs = ref<(HTMLElement | null)[]>([]);
  function setThumbsRef(el: HTMLElement | null, i: number) {
    thumbsRefs.value[i] = el;
  }
  // The last explicitly focused answer editor owns bottom docking. It intentionally outlives
  // textarea focus so users can select or copy prompt text without losing the editor.
  const composerOwnerQ = ref<number | null>(null);
  const dockedComposerQ = ref<number | null>(null);
  const ownerSeenInline = ref(false);
  const ownerManuallyActivated = ref(false);
  const ownerScrolledUpAfterActivation = ref(false);
  const composerAnchorRefs = ref<(HTMLElement | null)[]>([]);
  const composerHomeRefs = ref<(HTMLElement | null)[]>([]);
  const composerDockRef = ref<HTMLElement | null>(null);
  const composerDockTargetId = newComposerDockTargetId();
  /**
   * Set once a docking attempt left the editor outside this form's dock. The editor then stays inline for the rest of
   * the request (spec popup-pinned-composer §9): an unpinned editor beats an empty dock bar and an invisible editor.
   */
  let dockUnavailable = false;
  const composerInlineHeights: number[] = [];
  const composerHomeHeights: number[] = [];
  const composerSelections: { start: number; end: number }[] = [];
  let composerResizeObserver: ResizeObserver | null = null;
  let composingQ: number | null = null;
  let pendingDockTarget: number | null | undefined;
  let returnFocusQ: number | null = null;
  let programmaticFocusActivation: {
    qIndex: number;
    manuallyActivated: boolean;
  } | null = null;
  let nextSequentialFocusIsManual = false;
  /** Find-driven sequential navigation: skip auto-focusing the answer composer. */
  let suppressNextSeqFocus = false;
  let pendingFindRevealResolve: (() => void) | null = null;
  let lastContentScrollTop = 0;
  let upwardScrollIntentUntil = 0;
  let contentScrollIntentUntil = 0;

  function ensureComposerResizeObserver(): ResizeObserver | null {
    if (composerResizeObserver || typeof ResizeObserver === "undefined") {
      return composerResizeObserver;
    }
    composerResizeObserver = new ResizeObserver((entries) => {
      for (const entry of entries) {
        const el = entry.target as HTMLElement;
        const index = Number(el.dataset.composerIndex);
        if (Number.isNaN(index) || dockedComposerQ.value === index) continue;
        const height = entry.borderBoxSize?.[0]?.blockSize ?? entry.contentRect.height;
        if (el.dataset.composerPart === "anchor") composerInlineHeights[index] = height;
        else if (el.dataset.composerPart === "home") composerHomeHeights[index] = height;
      }
      scheduleScrollWork();
    });
    return composerResizeObserver;
  }

  function replaceObservedComposerRef(
    refs: (HTMLElement | null)[],
    el: HTMLElement | null,
    i: number,
    part: "anchor" | "home"
  ) {
    const old = refs[i];
    if (old === el) {
      // Skip DOM writes and forced reflow on repeated Vue patches once an element's height is known.
      if (!el || dockedComposerQ.value === i) return;
      const known = part === "anchor" ? composerInlineHeights[i] : composerHomeHeights[i];
      if ((known ?? 0) > 0) return;
      const height = el.getBoundingClientRect().height;
      if (part === "anchor") composerInlineHeights[i] = height;
      else composerHomeHeights[i] = height;
      return;
    }
    if (old) composerResizeObserver?.unobserve(old);
    refs[i] = el;
    if (!el) return;
    el.dataset.composerIndex = String(i);
    el.dataset.composerPart = part;
    ensureComposerResizeObserver()?.observe(el);
    const height = el.getBoundingClientRect().height;
    if (dockedComposerQ.value !== i) {
      if (part === "anchor") composerInlineHeights[i] = height;
      else composerHomeHeights[i] = height;
    }
  }

  function setComposerAnchorRef(el: HTMLElement | null, i: number) {
    replaceObservedComposerRef(composerAnchorRefs.value, el, i, "anchor");
  }

  function setComposerHomeRef(el: HTMLElement | null, i: number) {
    replaceObservedComposerRef(composerHomeRefs.value, el, i, "home");
  }

  function setComposerDockRef(el: HTMLElement | null) {
    composerDockRef.value = el;
  }

  function composerAnchorStyle(i: number): Record<string, string> | undefined {
    if (dockedComposerQ.value !== i) return undefined;
    const height = composerInlineHeights[i] ?? 0;
    return height > 0 ? { height: `${height}px` } : undefined;
  }

  function rememberComposerSelection(i: number) {
    const el = inputRefs.value[i];
    if (!el) return;
    composerSelections[i] = {
      start: el.selectionStart ?? el.value.length,
      end: el.selectionEnd ?? el.selectionStart ?? el.value.length,
    };
  }

  /** Whether the editor really sits in this form's dock. No editor mounted means nothing to judge. */
  function composerLanded(editor: Node | null | undefined): boolean {
    if (!editor) return true;
    const dock = composerDockRef.value;
    return !!dock && dock.contains(editor);
  }

  /** The Teleport did not deliver the editor to this form's dock: put it back inline and stop trying. */
  function abandonDock(
    i: number,
    shouldFocus: boolean,
    selection: { start: number; end: number } | undefined
  ) {
    console.warn("popup composer dock unavailable; keeping the answer editor inline", composerDockTargetId);
    dockUnavailable = true;
    dockedComposerQ.value = null;
    nextTick(() => {
      const back = inputRefs.value[i];
      if (shouldFocus && back) {
        focusComposer(i, ownerManuallyActivated.value);
        if (selection) back.setSelectionRange(selection.start, selection.end);
      }
      autoGrow(i);
      scheduleScrollWork();
    });
  }

  function setDockedComposer(next: number | null) {
    if (dockedComposerQ.value === next) return;
    const movingQ = next ?? dockedComposerQ.value ?? composerOwnerQ.value;
    if (movingQ === null) {
      dockedComposerQ.value = next;
      return;
    }
    if (composingQ === movingQ) {
      pendingDockTarget = next;
      return;
    }

    const el = inputRefs.value[movingQ];
    const hadFocus = !!el && document.activeElement === el;
    const selection = el
      ? {
          start: el.selectionStart ?? el.value.length,
          end: el.selectionEnd ?? el.selectionStart ?? el.value.length,
        }
      : composerSelections[movingQ];
    if (selection) composerSelections[movingQ] = selection;
    const shouldFocus = hadFocus || returnFocusQ === movingQ;
    dockedComposerQ.value = next;
    nextTick(() => {
      const moved = inputRefs.value[movingQ];
      if (next !== null && !composerLanded(moved)) {
        abandonDock(movingQ, shouldFocus, selection);
        return;
      }
      if (shouldFocus && moved) {
        focusComposer(movingQ, ownerManuallyActivated.value);
        if (selection) moved.setSelectionRange(selection.start, selection.end);
      }
      if (returnFocusQ === movingQ && next === null) returnFocusQ = null;
      autoGrow(movingQ);
      scheduleScrollWork();
    });
  }

  const dockedMaxHeightCache = new WeakMap<HTMLTextAreaElement, number>();
  function readDockedTextareaMaxHeight(textarea: HTMLTextAreaElement | null): number {
    if (!textarea) return DEFAULT_DOCKED_TEXTAREA_MAX_HEIGHT;
    const cached = dockedMaxHeightCache.get(textarea);
    if (cached !== undefined) return cached;
    const parsed = Number.parseFloat(
      getComputedStyle(textarea).getPropertyValue("--composer-docked-textarea-max-height")
    );
    const value = Number.isFinite(parsed) ? parsed : DEFAULT_DOCKED_TEXTAREA_MAX_HEIGHT;
    dockedMaxHeightCache.set(textarea, value);
    return value;
  }

  // Scroll padding is the space occupied by the translucent header and footer.
  // Both manual navigation and the pinned editor use the same readable area.
  function readingInsets(root: HTMLElement) {
    const style = getComputedStyle(root);
    return { start: parseFloat(style.scrollPaddingTop) || 0, end: parseFloat(style.scrollPaddingBottom) || 0 };
  }
  function readingViewport(root: HTMLElement) {
    const rect = root.getBoundingClientRect();
    const { start, end } = readingInsets(root);
    const top = rect.top + start;
    const bottom = rect.top + root.clientHeight - end;
    return { top, bottom, height: bottom - top };
  }

  function composerGeometry(i: number): ComposerDockGeometry | null {
    const root = contentRef.value;
    const anchor = composerAnchorRefs.value[i];
    if (!root || !anchor) return null;
    const viewport = root.getBoundingClientRect();
    const { start, end } = readingInsets(root);
    const anchorRect = anchor.getBoundingClientRect();
    const liveHomeHeight =
      dockedComposerQ.value === i
        ? 0
        : composerHomeRefs.value[i]?.getBoundingClientRect().height ?? 0;
    if (liveHomeHeight > 0) composerHomeHeights[i] = liveHomeHeight;
    const homeHeight = composerHomeHeights[i] ?? 0;
    if (homeHeight <= 0) return null;
    const textarea = inputRefs.value[i];
    const liveTextareaHeight =
      dockedComposerQ.value === i
        ? 0
        : textarea?.getBoundingClientRect().height ?? 0;
    const dockedTextareaMaxHeight = readDockedTextareaMaxHeight(textarea);
    const liveDockedHomeHeight =
      dockedComposerQ.value === i
        ? composerHomeRefs.value[i]?.getBoundingClientRect().height ?? 0
        : 0;
    const dockedHomeHeight =
      liveDockedHomeHeight > 0
        ? liveDockedHomeHeight
        : projectedDockedComposerHomeHeight(
            homeHeight,
            liveTextareaHeight,
            dockedTextareaMaxHeight
          );
    if (dockedHomeHeight <= 0) return null;
    const releasedHeight =
      dockedComposerQ.value === i
        ? composerDockRef.value?.getBoundingClientRect().height ?? 0
        : 0;
    return {
      homeTop: anchorRect.top,
      homeBottom: anchorRect.top + homeHeight,
      dockedHomeHeight,
      viewportTop: viewport.top + start,
      viewportBottom: viewport.bottom - end,
      viewportBottomAfterUndock: viewport.bottom - end + releasedHeight,
    };
  }

  function measureComposerDock() {
    // A group keeps its replies inline once any active composition can safely return home.
    if (noteOnGroupPage.value) {
      if (dockedComposerQ.value !== null) setDockedComposer(null);
      return;
    }
    const i = composerOwnerQ.value;
    if (i === null) {
      if (dockedComposerQ.value !== null) setDockedComposer(null);
      return;
    }
    if (dockedComposerQ.value !== null && dockedComposerQ.value !== i) {
      setDockedComposer(null);
      return;
    }
    const geometry = composerGeometry(i);
    if (!geometry) return;
    const currentlyDocked = dockedComposerQ.value === i;
    if (!currentlyDocked && isComposerHomeFullyVisible(geometry)) {
      ownerSeenInline.value = true;
    }
    const shouldDock = resolveComposerDocked(
      currentlyDocked,
      currentlyDocked ||
        (!dockUnavailable &&
          canComposerDock(
            focusedQ.value === i,
            ownerManuallyActivated.value,
            ownerSeenInline.value,
            ownerScrolledUpAfterActivation.value
          )),
      geometry
    );
    if (shouldDock !== currentlyDocked) setDockedComposer(shouldDock ? i : null);
  }

  watch(noteOnGroupPage, () => scheduleScrollWork());

  function activateComposer(i: number, manuallyActivated = true) {
    if (composerOwnerQ.value !== i) {
      if (dockedComposerQ.value !== null) setDockedComposer(null);
      composerOwnerQ.value = i;
      ownerSeenInline.value = false;
      ownerManuallyActivated.value = manuallyActivated;
      ownerScrolledUpAfterActivation.value = false;
      lastContentScrollTop = contentRef.value?.scrollTop ?? 0;
      returnFocusQ = null;
    } else if (manuallyActivated) {
      ownerManuallyActivated.value = true;
      if (dockedComposerQ.value === null) {
        ownerScrolledUpAfterActivation.value = false;
        lastContentScrollTop = contentRef.value?.scrollTop ?? 0;
      }
    }
    nextTick(() => {
      const geometry = composerGeometry(i);
      if (geometry && isComposerHomeFullyVisible(geometry)) {
        ownerSeenInline.value = true;
      }
      scheduleScrollWork();
    });
  }

  function focusComposer(i: number, manuallyActivated: boolean) {
    if (!acceptsInput()) return;
    const el = inputRefs.value[i];
    if (!el) return;
    programmaticFocusActivation = { qIndex: i, manuallyActivated };
    el.focus({ preventScroll: true });
    if (programmaticFocusActivation?.qIndex === i) {
      programmaticFocusActivation = null;
      activateComposer(i, manuallyActivated);
    }
  }

  let joinedDisplayedVisit = false;
  function suppressInitialComposerFocus() {
    joinedDisplayedVisit = true;
  }

  function focusComposerIfInitiallyVisible(i: number) {
    if (scope?.groupKind === "note" && scope.group?.openId.value !== scope.requestId) return;
    const geometry = composerGeometry(i);
    if (!geometry || composerHomeVisibleRatio(geometry) < 0.5) return;
    focusComposer(i, false);
  }

  function clearComposerOwner() {
    if (dockedComposerQ.value !== null) setDockedComposer(null);
    composerOwnerQ.value = null;
    ownerSeenInline.value = false;
    ownerManuallyActivated.value = false;
    ownerScrolledUpAfterActivation.value = false;
    returnFocusQ = null;
  }

  function endOtherComposer(i: number) {
    const focused = focusedQ.value;
    if (focused !== null && focused !== i) {
      inputRefs.value[focused]?.blur();
    }
    if (composerOwnerQ.value !== null && composerOwnerQ.value !== i) {
      clearComposerOwner();
    }
  }

  function onComposerCompositionStart(i: number) {
    composingQ = i;
  }

  function onComposerCompositionEnd(i: number) {
    if (composingQ === i) composingQ = null;
    // The text the input method committed may complete an `@word`.
    mention.refreshTodoMention(i, true);
    if (pendingDockTarget !== undefined) {
      pendingDockTarget = undefined;
      scheduleScrollWork();
    }
  }

  function resetComposerDock() {
    for (const el of composerAnchorRefs.value) if (el) composerResizeObserver?.unobserve(el);
    for (const el of composerHomeRefs.value) if (el) composerResizeObserver?.unobserve(el);
    composerOwnerQ.value = null;
    dockedComposerQ.value = null;
    dockUnavailable = false;
    ownerSeenInline.value = false;
    ownerManuallyActivated.value = false;
    ownerScrolledUpAfterActivation.value = false;
    composerAnchorRefs.value = [];
    composerHomeRefs.value = [];
    composerInlineHeights.length = 0;
    composerHomeHeights.length = 0;
    composerSelections.length = 0;
    composingQ = null;
    pendingDockTarget = undefined;
    returnFocusQ = null;
    programmaticFocusActivation = null;
    nextSequentialFocusIsManual = false;
    lastContentScrollTop = contentRef.value?.scrollTop ?? 0;
    upwardScrollIntentUntil = 0;
    contentScrollIntentUntil = 0;
  }
  // 当前聚焦的问题索引（null = 无）；驱动折叠输入框展开。
  const focusedQ = ref<number | null>(null);
  const sendKeyOffscreen = ref(false);
  // 待归属图片的目标题（「添加图片」按钮点选时设置）。
  let pendingPickQ = 0;
  // 弹窗刚上屏（原生「出现」动画期）短时吞掉 ⌘W：用户常按 ⌘W 关别的窗口，弹窗恰好此刻弹出会被误关。
  const APPEAR_GUARD_MS = 500;
  let appearGuardUntil = 0;
  // 键盘/按钮 setActive 后短暂锁定，避免随即的滚动事件把 active 改回去。
  let activeLockUntil = 0;
  // 导航滚动锁时长：需覆盖「聚焦展开(双 rAF) + smooth 滚动动画」的整个过程，否则动画尾段的滚动事件会让
  // scroll-spy 把 current 抢到别题（露出题顶=对齐顶部定位时，阅读线并不落在目标题，故必须锁到动画结束）。
  const NAV_LOCK_MS = 700;
  let io: IntersectionObserver | null = null;
  const scrolled = ref(false);
  // 内容是否已滚到最顶（scrollTop<=0）：用于纵向模式判断「首题的『上一个』能否再往上露出 message」。
  const atTop = ref(true);
  // 按住 ⌘/Ctrl 时高亮右侧快捷键 Badge（提示「此刻按数字即可选项」）。
  const cmdHeld = ref(false);
  // 取消二次确认（已有部分回答时）。
  const showCancelConfirm = ref(false);

  function syncContentScrollTop(top: number) {
    lastContentScrollTop = top;
    scrolled.value = top > 0;
    atTop.value = top <= 0;
  }

  function onScroll(e: Event) {
    const st = (e.target as HTMLElement).scrollTop;
    if (
      composerOwnerQ.value !== null &&
      Date.now() <= upwardScrollIntentUntil &&
      st < lastContentScrollTop - 0.5
    ) {
      ownerScrolledUpAfterActivation.value = true;
    }
    syncContentScrollTop(st);
    scheduleScrollWork(true);
  }

  function onContentWheel(e: WheelEvent) {
    if (e.deltaY !== 0) contentScrollIntentUntil = Date.now() + 500;
    if (e.deltaY < 0) upwardScrollIntentUntil = Date.now() + 500;
  }

  // 滚动定位「当前题」：用「比例阅读线」(proportional scroll-spy)——判定线在视口内的纵向位置
  // 随滚动进度 p=scrollTop/maxScroll 从顶部线性扫到底部（p=0→视口顶、p=1→视口底）。active =
  // 该线当前落在的题（即最后一个 top ≤ 线的题）。如此滚动进度被均匀分配给各题：滚到最顶=第一题、
  // 滚到底=末题、中间进度=中间题，**每题都有一段可达区间**（修复「内容仅略超视口时，一滑就从首题
  // 跳到末题、中间题选不中」）；且因用真实卡片边界，超长题在其铺满视口期间持续保持 active（高度自适应）。
  // Keep scroll-spy from overriding keyboard/button navigation during NAV_LOCK_MS.
  function readingLineY(root: HTMLElement): number {
    const r = readingViewport(root);
    const max = root.scrollHeight - root.clientHeight;
    const p = max > 0 ? Math.min(1, Math.max(0, root.scrollTop / max)) : 0;
    return r.top + p * r.height;
  }
  function activeForScroll(root: HTMLElement): number {
    const line = readingLineY(root);
    let next = 0;
    for (let i = 0; i < cardRefs.value.length; i++) {
      const el = cardRefs.value[i];
      if (!el) continue;
      if (el.getBoundingClientRect().top <= line) next = i;
    }
    return next;
  }
  let scrollRaf = 0;
  let scrollSpyPending = false;
  function scheduleScrollWork(fromScrollEvent = false) {
    if (!popupActive.value) return;
    // Geometry-only callers (keyboard activation, ResizeObserver, Teleport) must not hand the
    // current-question pointer back to scroll-spy. Preserve a real scroll intent if calls coalesce.
    if (fromScrollEvent) scrollSpyPending = true;
    if (scrollRaf) return;
    scrollRaf = requestAnimationFrame(() => {
      scrollRaf = 0;
      if (!popupActive.value) return;
      const hadScrollEvent = scrollSpyPending;
      const now = Date.now();
      const applyScrollSpy = shouldApplyScrollSpy(
        hadScrollEvent,
        verticalMode.value,
        now,
        activeLockUntil,
      );
      scrollSpyPending = false;
      if (applyScrollSpy) {
        const root = contentRef.value;
        if (root) {
          const next = activeForScroll(root);
          if (next !== current.value) current.value = next;
        }
      }
      measureComposerDock();
      if (mixedSend.value && verticalMode.value) sendKeyOffscreen.value = isCardOffScreen(cmdEnterFromQ.value);
      // User wheel/trackpad input may intentionally override an in-flight navigation lock. Outside
      // the lock, any real content scroll is eligible (including scrollbar-driven scrolling).
      if (
        hadScrollEvent &&
        (applyScrollSpy || now <= contentScrollIntentUntil)
      ) {
        deactivateOffscreenComposer();
      }
    });
  }

  // 建立/重建底部哨兵观察：哨兵进视口 → 该题「已看到」（兼容超长题）。
  function setupQuestionObserver() {
    io?.disconnect();
    io = null;
    if (!verticalMode.value) return;
    const root = contentRef.value;
    if (!root) return;
    const { start, end } = readingInsets(root);
    io = new IntersectionObserver(
      (entries) => {
        for (const en of entries) {
          if (!en.isIntersecting) continue;
          const idx = Number((en.target as HTMLElement).dataset.qSentinel);
          if (!Number.isNaN(idx)) markVisited(idx);
        }
      },
      { root, rootMargin: `${-start}px 0px ${-end}px 0px`, threshold: 0 }
    );
    for (const el of sentinelRefs.value) if (el) io.observe(el);
  }

  const pinned = ref(false);
  const sourceName = ref("the Loop");
  // Remote Mac origin state (null for local Mac requests).
  const remoteOrigin = ref<RemoteOrigin | null>(null);
  const popupKind = ref<"ask" | "permission" | "stop">("ask");
  const isRemote = computed(() => remoteOrigin.value !== null || !!scope?.remote?.value);
  const remoteHostId = computed(() => remoteOrigin.value?.hostId ?? "");
  const remoteHostName = computed(() => remoteOrigin.value?.hostName || remoteOrigin.value?.hostId || "");
  const remoteHostIcon = computed(() => remoteOrigin.value?.hostIcon ?? null);
  const remoteInlineAssets = computed<ReadonlyMap<string, import("../../lib/types").InlineAssetRef>>(() => {
    const map = new Map<string, import("../../lib/types").InlineAssetRef>();
    for (const item of remoteOrigin.value?.view?.inlineAssets ?? []) {
      for (const key of item.refKeys ?? []) map.set(key, item);
    }
    return map;
  });
  const remoteTodoRefs = computed<ReadonlyMap<string, import("../../lib/types").TodoRefState>>(() => {
    const map = new Map<string, import("../../lib/types").TodoRefState>();
    for (const item of remoteOrigin.value?.view?.refs ?? []) {
      if (item.kind === "todo" && item.id) map.set(item.id, item.state);
    }
    return map;
  });
  const remoteAgentRefs = computed<ReadonlyMap<string, import("../../lib/types").RemoteAgentRef>>(() => {
    const map = new Map<string, import("../../lib/types").RemoteAgentRef>();
    for (const item of remoteOrigin.value?.view?.refs ?? []) {
      if (item.kind === "agent" && item.id) map.set(item.id, item);
    }
    return map;
  });
  const remoteBodyState = ref<"loading" | "ready" | "failed">("ready");
  const remoteBodyError = ref<string | null>(null);
  let remoteBodyGeneration = 0;
  const remoteBodyReady = computed(() => !isRemote.value || remoteBodyState.value === "ready");
  const remoteActionWarning = computed(
    () => isRemote.value && (isConfirm.value || popupKind.value === "stop" || remoteOrigin.value?.popupKind === "stop" || remoteOrigin.value?.popupKind === "permission"),
  );
  function retryRemoteBody() {
    const id = scope?.requestId ?? request.value?.id ?? confirmRequest.value?.id;
    if (!id || !isRemote.value) return;
    remoteBodyState.value = "loading";
    remoteBodyError.value = null;
    popupRemoteRetryBody(id, ++remoteBodyGeneration).catch((err) => {
      remoteBodyState.value = "failed";
      remoteBodyError.value = String(err);
    });
  }
  const dismissingRemote = ref(false);
  function formatSubmissionError(error: unknown): string {
    const raw = String(error);
    if (isRemote.value && raw === "timeout") {
      return t("popup.remote.submitTimeout", { mac: remoteHostName.value || t("popup.inbox.thisMac") });
    }
    return raw;
  }
  async function dismissRemoteLocally() {
    const id = scope?.requestId ?? request.value?.id ?? confirmRequest.value?.id;
    if (!id || !isRemote.value || dismissingRemote.value) return;
    dismissingRemote.value = true;
    scope?.sending?.();
    try {
      await popupRemoteDismiss(id);
    } catch (err) {
      dismissingRemote.value = false;
      submissionError.value = formatSubmissionError(err);
    }
  }
  // 来源 workspace：名称用于标题区展示，完整路径用于 hover 提示。空则隐藏该元素。
  const projectName = ref("");
  const projectPath = ref("");
  const callerCwd = ref("");
  // 来源 agent：家族标识 + pid + 所在终端类型（决定 badge 是否可点击激活 tab）。
  const agentKind = ref("");
  const agentPid = ref<number | null>(null);
  const agentLaunchId = ref<string | null>(null);
  const agentConsoleSessionId = ref("");
  const agentSessionId = ref("");
  const agentSessionTitle = ref("");
  let earlySessionTitle: { requestId: string; title: string } | undefined;
  const agentTerminal = ref<string | null>(null);
  // agent badge 文案：本地化已知家族名；未知家族回退原始标识。
  const agentLabel = computed(() => {
    const k = agentKind.value;
    if (!k) return "";
    const label = t(`agents.kind.${k}`);
    return label === `agents.kind.${k}` ? k : label;
  });
  // macOS uses a pid/TTY; Windows uses a daemon-registered launch UUID.
  const agentFocusable = computed(
    () =>
      !isRemote.value &&
      (!!agentPid.value || !!agentLaunchId.value) &&
      isFocusableTerminal(agentTerminal.value)
  );
  // A local popup needs the session the daemon matched strictly; a remote one needs the origin Mac and the session
  // that Mac's own request view named (`agentSessionId` is split from the view's agent key), as the Agents window
  // lists that Mac's sessions under the same pair.
  const agentConsoleAvailable = computed(() =>
    isRemote.value
      ? remoteHostId.value.length > 0 && agentSessionId.value.length > 0
      : agentConsoleSessionId.value.length > 0
  );

  // 点击 agent badge：聚焦该 agent 所在终端的 tab（仅在需要用户操作时提示，其余静默记录日志）。
  async function onFocusAgentTerminal() {
    if (!agentFocusable.value) return;
    try {
      await focusAgentTerminal(agentPid.value, agentLaunchId.value);
    } catch (err) {
      const msg = String(err);
      if (msg.includes("rex_remote_control_required")) {
        showDropNotice({ level: "warn", text: t("agents.rexRemoteControlRequired") });
      }
      console.warn("focus agent terminal failed", err);
    }
  }

  // Local: shown only once the daemon matched the session strictly; the backend takes the target session from its own
  // state, so the frontend takes no part in addressing. Remote: the Agent runs on the origin Mac, so the window opens
  // on that Mac and the session its request view named.
  function openAgentConsoleWindow() {
    const opened = isRemote.value
      ? openConsoleTarget(remoteHostId.value, agentSessionId.value)
      : openAgentConsole(scope?.requestId);
    opened.catch((err) => {
      console.warn("open agent console failed", err);
    });
  }

  // 点击 workspace badge：在文件管理器打开该目录。
  async function onOpenWorkspace() {
    if (isRemote.value || !projectPath.value) return;
    try {
      await openPath(projectPath.value, scope?.requestId);
    } catch (err) {
      console.warn("open workspace failed", err);
    }
  }

  const questions = computed<Question[]>(() => request.value?.questions ?? []);
  const total = computed(() => questions.value.length);
  const isMulti = computed(() => total.value > 1);
  // 开关：多问题是否纵向同时显示（来自 popup_init，出厂默认开）。verticalMode = 开关开 且 多问题。
  // 关 / 单问题 → 旧版「一次一题 + 上/下一步」（sequential）。
  const verticalEnabled = ref(true);
  const verticalMode = computed(() => verticalEnabled.value && isMulti.value);
  // 拖拽悬停中的目标题（纵向布局才有意义）：驱动卡片高亮，松手前即可看出落点。
  const dropTargetQ = ref<number | null>(null);
  // In an inbox the page's window-level controller routes the drop and does the aiming (PopupScope.dropReceiver);
  // this request only shows what it is aimed at. A standalone popup listens and aims by itself.
  const routedByPage = !!scope?.dropReceiver;
  const inboxAim = computed(() => scope?.dropAim?.value);
  const aimedQuestion = computed(() => routedByPage
    ? inboxAim.value?.card ? inboxAim.value.question : null
    : dropTargetQ.value);
  // The pill over the aimed card, and over the whole body when no card is aimed at (a single question reads "this request").
  const dropCardLabel = computed(() => {
    if (!routedByPage || aimedQuestion.value === null) return undefined;
    return isNote.value ? t("popup.inbox.dropToNote") : t("popup.inbox.dropToQuestion", { n: aimedQuestion.value + 1 });
  });
  const dropHint = computed(() => {
    const aim = inboxAim.value;
    if (!aim || aim.card) return null;
    return isMulti.value ? t("popup.inbox.dropToQuestion", { n: aim.question + 1 }) : t("popup.inbox.dropToRequest");
  });
  // What became of the last drop, when it is worth saying (dropFeedback.ts). An inbox page shows its own notice, which also
  // names the request; a standalone popup shows this one under its title bar.
  const dropNotice = ref<DropNotice | null>(null);
  let dropNoticeTimer: ReturnType<typeof setTimeout> | null = null;
  function showDropNotice(notice: DropNotice | null) {
    if (dropNoticeTimer) clearTimeout(dropNoticeTimer);
    dropNoticeTimer = null;
    dropNotice.value = notice;
    if (notice) dropNoticeTimer = setTimeout(() => { dropNoticeTimer = null; dropNotice.value = null; }, NOTICE_MS[notice.level]);
  }
  const dropWords = (): DropWords => ({ t, mac: isMac, paste: primaryShortcutLabel("v") });
  // The diagnostic log of the drags this popup sees itself (a standalone one; an inbox page logs its window's drags).
  const dragLog = createDragLog(entry => { void popupDropLog(entry); }, () => ({ requestId: request.value?.id ?? scope?.requestId ?? null }));
  // Passive scrolling only changes `current` (the viewport card). While an editor retains DOM
  // focus, every user action stays owned by that editor until an explicit cross-question action.
  const actionQuestionIndex = computed(() =>
    verticalMode.value
      ? resolveActionQuestionIndex(current.value, focusedQ.value)
      : current.value
  );
  const actionQuestion = computed<Question | null>(
    () => questions.value[actionQuestionIndex.value] ?? null
  );
  const inputRef = computed<HTMLTextAreaElement | null>(
    () => inputRefs.value[actionQuestionIndex.value] ?? null
  );
  const replyAttachmentsDisabled = computed(() => selectOnly.value || noteReplyDisabled.value || wakeAsked.value);
  // 单选：选项渲染为 radio，每题恰好一个（D11）。
  const single = computed(() => request.value?.single ?? false);
  // whats-next 提问（spec todo-whats-next D2/D7）：待办已是问题选项本体，折叠区不重复渲染 chip。
  const whatsNext = computed(() => request.value?.whatsNext ?? false);
  // The todo options of this question are the project's live queue (docs/specs/todo-list-actions.md D9–D10):
  // What's next, and a Stop confirmation of a project. The todos are rows of the question itself, so the folded
  // "Todos" section is not drawn for it, and the rows carry the complete / delete / add actions.
  const liveTodoOptions = computed(() => !!(request.value?.whatsNext || request.value?.todoQueue));
  const liveTodoLayout = computed<LiveTodoLayout>(() => (request.value?.whatsNext ? "whatsNext" : "stop"));
  // What the daemon made of a live queue's question: its options that carry no todo (the live todos go before or
  // between them).
  let liveStaticOptions: Question["predefinedOptions"] = [];

  // ===== 待办下拉区（spec todo-whats-next D7，第 11 轮改版）=====
  // 该提问项目的待办列表；直读 todos.json（经后端命令），渲染后异步加载不阻塞首屏。
  // The origin Mac resolves remote claims. Local entries also have a lease deadline.
  type PopupTodo = TodoEntry & { claimedBy?: string | null; threadCount?: number };
  const todos = ref<PopupTodo[]>([]);
  const todoClaims = shallowRef(new Map<string, string>());
  // A remote list only includes the count, while local entries include the discussion itself.
  const todoDiscussions = computed(() =>
    new Map(todos.value.map((todo) => [todo.id, todo.thread?.length ?? todo.threadCount ?? 0])),
  );
  let claimDeadline: number | undefined;
  // Move claimed choices behind available ones before folding. Leave the project queue
  // (and the order used for mentions) intact.
  const todoChoices = computed(() => {
    const claims = todoClaims.value;
    if (!claims.size) return todos.value;
    return [...todos.value].sort((a, b) => Number(claims.has(a.id)) - Number(claims.has(b.id)));
  });
  // The queue has been read once. Until then the section (or the add row of a live queue) stays out, so it does not
  // flash in as an empty entry and then jump when the rows arrive.
  const todosLoaded = ref(false);
  const todosOpen = ref(false);
  // Whether a live queue (What's next / Stop) lists all todos instead of only the first LIVE_TODO_COLLAPSED_COUNT.
  const liveTodosExpanded = ref(false);
  const liveTodosCount = computed(() => todos.value.length);
  const liveTodosCanFold = computed(
    () => liveTodoOptions.value && todosLoaded.value && todos.value.length > LIVE_TODO_COLLAPSED_COUNT,
  );
  function toggleLiveTodosExpanded() {
    liveTodosExpanded.value = !liveTodosExpanded.value;
    applyTodos(todos.value);
  }
  // Picks become links in the last answer.
  const todoChosenIds = ref<string[]>([]);
  const todoChosenSnapshots = ref<Record<string, TodoEntry>>({});
  // 点选作答在严格选择（禁自由文本）之外都启用；选中文本恒并入**最后一题**的回答。
  const todoChipsEnabled = computed(() => !isNote.value && !selectOnly.value);
  // 跟在最后一个问题后面：折叠的「待办 N」区，项目没有待办时是一个「＋ 添加待办」入口（docs/specs/todo-list-actions.md D7）。
  // 实时队列选项（whats-next / Stop）不显示（待办已是选项本体）；无项目 key（未知 workspace）时无法归属，隐藏；
  // sequential 多题模式只在最后一题的面板显示；开发验证请求（非测试 profile）没有。
  const todoSectionVisible = computed(
    () =>
      todosLoaded.value &&
      !!projectPath.value &&
      !!request.value &&
      !isNote.value &&
      !liveTodoOptions.value &&
      (!request.value.message.development || !!request.value.message.development.testProfile) &&
      (verticalMode.value || current.value === total.value - 1)
  );
  // The pane being shown has a todo list with an add row for the request's project: ⌘T goes there instead of the Todos window.
  const hasTodoList = computed(
    () =>
      todosLoaded.value &&
      !!projectPath.value &&
      !!request.value &&
      !isConfirm.value &&
      (liveTodoOptions.value || todoSectionVisible.value)
  );
  const selectedTodos = computed(() =>
    todoChosenIds.value
      .map((id) => todoChosenSnapshots.value[id])
      .filter((todo): todo is TodoEntry => !!todo)
  );

  /** Forget the local pick of a todo (it is being completed or deleted): the section's, or the live option's. */
  function unpickTodo(id: string) {
    todoChosenIds.value = todoChosenIds.value.filter((x) => x !== id);
    delete todoChosenSnapshots.value[id];
    if (!liveTodoOptions.value) return;
    const option = questions.value[0]?.predefinedOptions.find((candidate) => candidate.todoId === id);
    if (option) chosenByQ.value[0] = (chosenByQ.value[0] ?? []).filter((text) => text !== option.text);
  }

  /**
   * Show the project's queue: the section's rows, or the live options of the question. Picks of todos that are gone
   * (completed, deleted, here or anywhere else) go with them.
   */
  function applyTodos(latest: PopupTodo[]) {
    todos.value = latest;
    const claims = new Map<string, string>();
    const now = Date.now();
    let deadline = Infinity;
    for (const { id, claim, claimedBy } of latest) {
      if (claim && claim.leaseUntilMs > now) {
        claims.set(id, claim.agentKind);
        deadline = Math.min(deadline, claim.leaseUntilMs);
      } else if (claimedBy) {
        claims.set(id, claimedBy);
      }
    }
    todoClaims.value = claims;
    // An expiring lease has no matching file-change event.
    window.clearTimeout(claimDeadline);
    if (deadline < Infinity) {
      claimDeadline = window.setTimeout(() => applyTodos(todos.value), deadline - now);
    }
    const asked = request.value;
    if (liveTodoOptions.value && asked) {
      const question = asked.questions[0];
      if (!question) return;
      const refreshed = refreshWhatsNextTodos(
        question.predefinedOptions,
        liveStaticOptions,
        todoChoices.value,
        chosenByQ.value[0] ?? [],
        t("popup.todos.optionPrefix"),
        (count) => t("common.attachmentBadge", { n: count }),
        liveTodoLayout.value,
        liveTodosExpanded.value,
        todoActions.completingTodoIds.value,
      );
      question.predefinedOptions = refreshed.options;
      chosenByQ.value[0] = refreshed.selectedOptions;
      return;
    }
    // External deletes/completions must also clear stale local selections.
    const liveIds = new Set(latest.map((todo) => todo.id));
    todoChosenIds.value = todoChosenIds.value.filter((id) => liveIds.has(id));
    for (const id of Object.keys(todoChosenSnapshots.value)) {
      if (!liveIds.has(id)) delete todoChosenSnapshots.value[id];
    }
  }

  let todoLoadGeneration = 0;
  async function loadTodos() {
    if (!projectPath.value || !request.value) return;
    const generation = ++todoLoadGeneration;
    try {
      let latest: PopupTodo[];
      if (isRemote.value) {
        const reqId = scope?.requestId ?? request.value.id;
        if (!reqId || !remoteBodyReady.value) return;
        const remoteList = await popupRemoteTodosGet(reqId);
        if (generation !== todoLoadGeneration) return;
        latest = (remoteList.pending ?? []).map((item) => ({
          id: item.id,
          text: item.text,
          createdAtMs: item.createdAtMs,
          claimedBy: item.claimedBy,
          threadCount: item.thread,
          attachments: item.att
            ? Array.from({ length: item.att }, (_, idx) => ({
                id: `${item.id}-${idx}`,
                name: "",
                path: "",
                sourcePath: "",
                storage: "managed" as const,
                size: 0,
                isImage: false,
                available: false,
              }))
            : undefined,
        }));
      } else {
        latest = await todosList(projectPath.value);
        if (generation !== todoLoadGeneration) return;
      }
      applyTodos(latest);
      todosLoaded.value = true;
    } catch {
      /* 旧后端无此命令或远端暂不可达：待办区保持空 */
    }
  }

  function toggleTodo(id: string) {
    // A todo that is being completed is no choice any more.
    if (!todoChipsEnabled.value || todoActions.isTodoCompleting(id)) return;
    const i = todoChosenIds.value.indexOf(id);
    if (i >= 0) {
      todoChosenIds.value.splice(i, 1);
      delete todoChosenSnapshots.value[id];
    } else {
      const todo = todos.value.find((entry) => entry.id === id);
      if (!todo) return;
      todoChosenSnapshots.value[id] = {
        ...todo,
        attachments: (todo.attachments ?? []).map((attachment) => ({ ...attachment })),
      };
      todoChosenIds.value.push(id);
    }
  }

  const currentQuestion = computed<Question | null>(
    () => questions.value[current.value] ?? null
  );
  // 旧版（sequential）单题代理：作用于「当前题」，供 v-else 单题面板复用旧模板写法。
  const userInput = computed<string>({
    get: () => inputByQ.value[current.value] ?? "",
    set: (v) => {
      if (current.value < inputByQ.value.length) inputByQ.value[current.value] = v;
    },
  });
  const images = computed(() => imagesByQ.value[current.value] ?? []);
  const replyFiles = computed(() => replyFilesByQ.value[current.value] ?? []);
  // 旧版切题左右滑动方向 + 过渡名；「全部看过」用于 sequential 模式显示发送按钮。
  const slideDir = ref<"next" | "prev">("next");
  const transitionName = computed(() =>
    slideDir.value === "next" ? "q-slide-next" : "q-slide-prev"
  );
  const allViewed = computed(
    () => visited.value.length > 0 && visited.value.every(Boolean)
  );
  // 旧版单题面板的头部 ref（切题时滚到顶）。
  const qHeaderRef = ref<HTMLElement | null>(null);
  // 共享 Message（描述 + 附件）。无 -q 时 text 为空（第一个参数已提升为问题）。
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
  // 存在 Message（描述/附件）或多题时，窗口标题用「Message from」。
  const hasMessageArea = computed(() => showDescription.value || isMulti.value);
  // 存在 Message（描述/附件）或多题时，显示问题头部以区隔 Message 与 Question；题干自己就是 Message 时没有可区隔的。
  const showQuestionHeader = computed(
    () => (showDescription.value && !questionAsMessage.value) || isMulti.value
  );
  // 顶栏来源头部：默认来源 "the Loop"（human-in-the-loop 固定短语）强制英文；
  // 自定义来源跟随界面语言（与后端 i18n::source_header 规则一致）。
  const DEFAULT_SOURCE_NAME = "the Loop";
  const headerTitle = computed(() => {
    const key = hasMessageArea.value ? "popup.messageFrom" : "popup.questionFrom";
    const named = { source: sourceName.value };
    return sourceName.value === DEFAULT_SOURCE_NAME
      ? t(key, named, { locale: "en" })
      : t(key, named);
  });
  // 标题内联 agent 胶囊：探测到 agent 且未定制来源名时，把「the Loop」文字替换为 agent 胶囊本身
  // （后端未定制时已把来源名解析为 agent 名，故 sourceName 可能等于 agentLabel；MCP 下后端回退
  // "the Loop" 但前端经 AgentResolved 拿到 agentKind，故再判默认值）。
  const agentInline = computed(
    () =>
      (!!agentLabel.value &&
        (sourceName.value === DEFAULT_SOURCE_NAME ||
          sourceName.value === agentLabel.value)) ||
      (!agentLabel.value && !!sourceName.value)
  );
  // 内联模式把「Message from {source}」按 {source} 占位切成前后两段，胶囊嵌入中间。
  // 文案强制英文（与默认 "the Loop" 一致）：英文 source 在句尾，故前缀「Message from」、后缀为空，
  // 渲染为「Message from [Cursor] [Project]」，规避中文「来自 [胶囊] 的消息」夹在句中的观感。
  const SOURCE_SLOT = "\u0000";
  const headerParts = computed(() => {
    const key = hasMessageArea.value ? "popup.messageFrom" : "popup.questionFrom";
    const full = t(key, { source: SOURCE_SLOT }, { locale: "en" });
    const idx = full.indexOf(SOURCE_SLOT);
    if (idx < 0) return { prefix: full, suffix: "" };
    // 去掉占位两侧空白，由 .brand 的 flex gap 统一提供胶囊间距，避免空格叠加。
    return {
      prefix: full.slice(0, idx).trimEnd(),
      suffix: full.slice(idx + SOURCE_SLOT.length).trimStart(),
    };
  });
  // 统一渲染：非内联 → 前缀=完整标题、后缀空；内联 → 拆分后的前后缀（胶囊夹在中间）。
  const headerPrefix = computed(() =>
    agentInline.value ? headerParts.value.prefix : headerTitle.value
  );
  const headerSuffix = computed(() =>
    agentInline.value ? headerParts.value.suffix : ""
  );
  // 弹窗头部时间：提问创建时刻（epoch ms，daemon 上送；冷/单进程为弹窗构造时刻）。0/缺失=不显示。
  const createdAtMs = ref(0);
  // 每秒 tick，让相对时间随停留时长自动走字（与请求内容解耦）。
  const sharedClock = acquireSharedClock();
  const nowMs = sharedClock.nowMs;
  // 相对时间：满一天改绝对时间（Q2 甲）。<5s 刚刚 / <60s N 秒前 / <60min N 分钟前 / <24h N 小时前。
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
    // 满一天：绝对时间（跟随系统语言/格式）。
    return new Date(created).toLocaleString();
  });
  // hover 精确绝对时间（title）。
  const popupTimeAbs = computed(() =>
    createdAtMs.value ? new Date(createdAtMs.value).toLocaleString() : ""
  );
  // 多题显示「Question i/n」；单题（仅在有 Message 时显示头部）只显示「Question」。
  const questionHeaderLabel = computed(() =>
    isMulti.value
      ? t("popup.question.indexed", { i: current.value + 1, n: total.value })
      : t("popup.question.single")
  );
  // 「已看到」：卡片底部进视口（IntersectionObserver）或曾被设为当前题（setActive）。
  // 多问题发送按钮出现条件 = 最后一题已看到；单问题恒真。
  const lastSeen = computed(
    () => !isMulti.value || (visited.value[total.value - 1] ?? false)
  );
  const hasAnyAnswer = computed(
    () =>
      questions.value.some((_, i) => isAnswered(i)) ||
      todoChosenIds.value.length > 0
  );
  // 严格选择下「必须选中才能提交」：每个有选项的问题都需至少一个勾选。
  const strictChosen = computed(() => questions.value.every((_, i) => (chosenByQ.value[i]?.length ?? 0) > 0));
  // An armed directive is itself a reply ("I'm away", "stop using AskHuman"): it may go out with the
  // questions left unanswered, also in strict-choice mode.
  const canSubmit = computed(() => {
    if (!remoteBodyReady.value) return false;
    if (picturesPending.value) return false;
    if (armedDirective.value) return true;
    if (!selectOnly.value) return true;
    return strictChosen.value;
  });
  function answersIntent(intent: SendIntent) {
    if (selectOnly.value && !strictChosen.value) return false;
    if (intent.kind === "preset") return !!intent.text.trim() && presetTargets() > 0;
    return intent.kind === "armed" || hasAnyContent.value;
  }
  function defaultSendIntent(): SendIntent {
    const directive = quickReply.quickReplyDirective.value;
    return directive ? { kind: "armed", directive: { ...directive } } : { kind: "answer" };
  }
  const mixedSend = computed(() => scope?.group?.mixedSend.value === true);
  const mixedPageSending = computed(() => scope?.mixedPageSending?.value === true);
  const canCancelMixedPage = computed(() => mixedSend.value && scope!.canCancelPage!());
  const canSendMixedPage = computed(() => mixedSend.value && scope!.group!.canSendPage(defaultSendIntent()));
  function requestSendIntent(intent: SendIntent) {
    scope!.group!.sendMixed(intent);
  }
  // Passive scrolling does not change whether the unified action target is the last question.
  const onLastQuestion = computed(
    () => actionQuestionIndex.value === total.value - 1
  );

  // 「上一个」是否可用：纵向模式下即使在首题，只要还没滚到最顶（上方 message 未露全）就可用（点它=露出 message）；
  // 旧版顺序模式仍是「非首题才可用」。
  const canGoPrev = computed(() =>
    verticalMode.value
      ? !(actionQuestionIndex.value === 0 && atTop.value)
      : current.value > 0
  );

  const cmdEnterFromQ = computed(() => actionQuestionIndex.value);
  watch([mixedSend, verticalMode, cmdEnterFromQ, contentRef], () => {
    if (mixedSend.value && verticalMode.value) scheduleScrollWork();
  }, { flush: "post" });

  const mixedSendKey = computed<"next" | "submit" | null>(() => {
    if (!mixedSend.value || scope!.group!.mixedFinishId.value !== null) return null;
    if (!verticalMode.value) return isMulti.value && !onLastQuestion.value ? "next" : "submit";
    const from = cmdEnterFromQ.value;
    const target = verticalSendKeyTarget(from, sendKeyOffscreen.value);
    if (target < 0) return "submit";
    return target === from + 1 ? "next" : null;
  });
  // 纵向模式下 ⌘↵ 是否会「提交」：已看完全部 且 快捷键目标题之后再无未答题（含焦点在末题时恒真）。
  // 与 onCmdEnter 的分支完全一致——「谁挂 ⌘↵ = ⌘↵ 就干谁」，故 ⌘↵ 角标据此挂在提交按钮上。
  const cmdEnterWillSubmit = computed(
    () =>
      verticalMode.value &&
      lastSeen.value &&
      nextUnansweredAfter(cmdEnterFromQ.value) < 0
  );
  // 提交按钮挂发送快捷键角标 / 为主按钮：纵向按 cmdEnterWillSubmit，旧版顺序沿用 onLastQuestion。
  const submitShowsCmdEnter = computed(() =>
    verticalMode.value ? cmdEnterWillSubmit.value : onLastQuestion.value
  );
  /** Label for the submit shortcut badge (⌘↵ vs ↵). */
  const submitKeyLabel = computed(() =>
    submitWithBareEnter.value ? "↵" : primaryShortcutLabel("enter")
  );
  const submitPrimary = computed(() => submitShowsCmdEnter.value);
  // 下一个是否主按钮：末题从不主；否则在「提交尚未成为主按钮」时为主（读题引导）。
  const nextPrimary = computed(
    () => !onLastQuestion.value && !submitPrimary.value
  );

  // CMD+数字 选项快捷键上限（1-9）；超出的选项不分配快捷键。
  const OPTION_HOTKEY_MAX = 9;
  function optionHotkey(i: number): string | null {
    return i < OPTION_HOTKEY_MAX ? primaryShortcutLabel(String(i + 1)) : null;
  }

  function isAnswered(i: number): boolean {
    return (
      (chosenByQ.value[i]?.length ?? 0) > 0 ||
      (inputByQ.value[i]?.trim().length ?? 0) > 0 ||
      (imagesByQ.value[i]?.length ?? 0) > 0 ||
      (replyFilesByQ.value[i]?.length ?? 0) > 0
    );
  }

  // 折叠输入仅在纵向模式生效：默认 1 行，聚焦或已有内容时展开。单题 / 旧版顺序模式恒展开。
  function expandedQ(i: number): boolean {
    if (!verticalMode.value) return true;
    return (
      dockedComposerQ.value === i ||
      focusedQ.value === i ||
      (inputByQ.value[i]?.trim().length ?? 0) > 0
    );
  }
  // 仅「当前题」显示 ⌘1–9 角标（避免每题都冒出 ⌘1）。
  function cardOptionHotkey(qIndex: number, optIndex: number): string | null {
    if (isMulti.value && qIndex !== actionQuestionIndex.value) return null;
    return optionHotkey(optIndex);
  }

  // 提问附带的文件附件（AI→人，仅展示）：Message 级，顶部常驻，不随题切换。
  const attachments = computed<FileAttachment[]>(
    () => request.value?.message.files ?? []
  );

  // Mirror RequestView::remote_asset_at so inline references share explicit attachment slots.
  const remoteAttachments = computed(() => {
    const assets = [...(remoteOrigin.value?.attachments ?? [])];
    const seen = new Set(assets.map(asset => asset.assetId));
    for (const { status, asset } of remoteOrigin.value?.view?.inlineAssets ?? []) {
      if (status !== "file" || !asset || seen.has(asset.assetId)) continue;
      seen.add(asset.assetId);
      assets.push(asset);
    }
    return assets;
  });

  // ===== 子域接线：附件 / 自更新 =====
  const attach = useAttachments({
    remote: isRemote, remoteAttachments, remoteInlineAssets, attachments,
    requestId: computed(() => request.value?.id ?? ""), active: popupActive,
    layout: scope?.preview, mayCancelRead: scope?.mayCancelPreviewRead, replyImages: imagesByQ,
    replyImageElement: (q, i) => thumbsRefs.value[q]?.querySelector<HTMLElement>(`.thumb-preview[data-image-index="${i}"]`) ?? null,
  });
  const update = useUpdateState({ codeCopyLabels });

  // 托盘「待答」子菜单点击本弹窗时，边框闪烁一次（accent 蓝脉冲）。
  const flashing = ref(false);
  let flashTimer: number | undefined;
  let unlistenDrop: UnlistenFn | null = null;
  let unlistenSettings: UnlistenFn | null = null;
  let unlistenCloseReq: UnlistenFn | null = null;
  let unlistenFlash: UnlistenFn | null = null;
  let unlistenSessionTitle: UnlistenFn | undefined;
  let unlistenAgent: UnlistenFn | null = null;
  let unlistenTodos: UnlistenFn | null = null;
  // 方案6 预热弹窗：daemon 领用时 emit 的唤醒事件，前端据此 pull 请求并渲染。
  let unlistenShow: UnlistenFn | null = null;
  let unlistenNativePreview: UnlistenFn | null = null;
  let unlistenBodyState: UnlistenFn | null = null;

  function triggerFlash() {
    // 重启动画：先关再于下一帧开，确保连续点击也能重新触发。
    flashing.value = false;
    if (flashTimer) window.clearTimeout(flashTimer);
    requestAnimationFrame(() => {
      flashing.value = true;
      // 两次脉冲约 0.6s 后复位。
      flashTimer = window.setTimeout(() => {
        flashing.value = false;
      }, 700);
    });
  }

  // Open authored Markdown links externally without navigating the popup document.
  function onContentClick(e: MouseEvent) {
    // 代码块的拷贝按钮优先处理（命中即结束，不再走链接逻辑）。
    if (handleCodeCopyClick(e)) return;
    handleMarkdownLinkClick(e, projectPath.value);
  }

  async function togglePin() {
    pinned.value = !pinned.value;
    try {
      await getCurrentWindow().setAlwaysOnTop(pinned.value);
      if (scope?.pin) scope.pin.value = pinned.value;
    } catch {
      pinned.value = !pinned.value;
    }
  }

  function openSettingsWindow() {
    openSettings().catch(() => {});
  }

  // ===== 设置向导提示条：页脚上方、指向仍有未决问题的向导页（一次性） =====
  // v1 只有「远程回答」一项（无 IM 渠道且没关闭过）；点「去配置」与 ✕ 都记为该项已决定。
  const setupHint = ref<SetupHint | null>(null);

  function setupHintAct() {
    const hint = setupHint.value;
    if (!hint) return;
    setupHint.value = null;
    popupSetupHintDismiss(hint.id).catch(() => {});
    openSetup(hint.page).catch(() => {});
  }

  function setupHintDismiss() {
    const hint = setupHint.value;
    if (!hint) return;
    setupHint.value = null;
    popupSetupHintDismiss(hint.id).catch(() => {});
  }

  function openHistoryWindow() {
    openHistory(scope?.requestId).catch(() => {});
  }

  // The key of this Mac's own todo project that the project of a remote popup is joined with through todo sync (the
  // same repository), or null: the origin Mac names no repository (its sync is off, or the project has no git remote),
  // or this Mac has no todo of that repository. It is read once after the first paint; opening resolves it again, so a
  // stale answer only costs the fallback to the page's own list.
  const remoteTodosProject = ref<string | null>(null);
  function remoteRequestId(): string | null {
    return isRemote.value ? (scope?.requestId ?? request.value?.id ?? confirmRequest.value?.id ?? null) : null;
  }
  function loadRemoteTodosProject() {
    remoteTodosProject.value = null;
    const id = remoteRequestId();
    if (!id || !remoteOrigin.value?.originRepo) return;
    popupRemoteTodosProject(id).then(
      (key) => {
        if (!disposed && remoteRequestId() === id) remoteTodosProject.value = typeof key === "string" && key ? key : null;
      },
      (err) => console.warn("remote popup todos project failed", err),
    );
  }
  /** Opens this Mac's Todos window on the project of a remote popup; false when it has none (nothing was opened). */
  async function openRemoteTodosWindow(): Promise<boolean> {
    const id = remoteRequestId();
    if (!id || remoteTodosProject.value === null) return false;
    try {
      const opened = await popupRemoteTodosOpen(id);
      if (!opened) remoteTodosProject.value = null;
      return opened;
    } catch (err) {
      console.warn("open todos window for a remote popup failed", err);
      return false;
    }
  }

  function openTodosWindow() {
    if (isRemote.value) {
      void openRemoteTodosWindow();
      return;
    }
    openTodos(projectPath.value || null).catch(() => {});
  }

  // 切换某题的选项（带题索引，供选项点击 / CMD+数字 复用）。
  function toggle(qIndex: number, option: string) {
    const arr = chosenByQ.value[qIndex];
    if (!arr) return;
    // A todo that is being completed is no choice any more.
    const optionTodoId = questions.value[qIndex]?.predefinedOptions.find((candidate) => candidate.text === option)?.todoId;
    if (todoActions.isTodoCompleting(optionTodoId)) return;
    if (
      (focusedQ.value !== null && focusedQ.value !== qIndex) ||
      (composerOwnerQ.value !== null && composerOwnerQ.value !== qIndex)
    ) {
      speech.stopListening();
    }
    endOtherComposer(qIndex);
    const syncCollapsedLiveTodos = () => {
      // Unpicking a todo beyond the collapsed slice while folded lets it fold back away, matching iOS.
      if (qIndex === 0 && liveTodoOptions.value && !liveTodosExpanded.value && todosLoaded.value) {
        applyTodos(todos.value);
      }
    };
    const i = arr.indexOf(option);
    if (whatsNext.value && i < 0) {
      const options = questions.value[qIndex]?.predefinedOptions;
      const end = options?.[options.length - 1]?.text;
      if (option === end) {
        arr.splice(0, arr.length, option);
        syncCollapsedLiveTodos();
        return;
      }
      const endAt = end === undefined ? -1 : arr.indexOf(end);
      if (endAt >= 0) arr.splice(endAt, 1);
    }
    // 单选：选中即替换为唯一项；再次点击当前选中项则清空（保留"可不选"，除非严格模式）。
    if (single.value) {
      if (i >= 0) arr.splice(0, arr.length);
      else arr.splice(0, arr.length, option);
      syncCollapsedLiveTodos();
      return;
    }
    if (i >= 0) arr.splice(i, 1);
    else arr.push(option);
    syncCollapsedLiveTodos();
  }

  // Toggle an option on the unified action target. If passive scrolling moved its card away,
  // Cmd+1–9 reveals the card after selecting while retaining editor focus.
  function toggleByIndex(i: number) {
    const qIndex = actionQuestionIndex.value;
    const opts = actionQuestion.value?.predefinedOptions;
    if (!opts || i < 0 || i >= opts.length) return;
    toggle(qIndex, opts[i].text);
    if (!verticalMode.value) return;
    setActive(qIndex, false);
    activeLockUntil = Date.now() + NAV_LOCK_MS;
    nextTick(() => {
      activeLockUntil = Date.now() + NAV_LOCK_MS;
      scrollQuestionIntoView(qIndex);
    });
  }

  // 点「添加图片」：记录目标题后唤起文件选择。
  function pickFiles(qIndex: number) {
    if (replyAttachmentsDisabled.value) return;
    activateComposer(qIndex);
    pendingPickQ = qIndex;
    fileRef.value?.click();
  }

  async function addFiles(files: FileList | File[], qIndex: number) {
    if (replyAttachmentsDisabled.value) return;
    endOtherComposer(qIndex);
    const added = await readingPictures(async () => {
      let count = 0;
      for (const file of Array.from(files)) {
        if (!file.type.startsWith("image/")) continue;
        const data = await fileToDataUrl(file);
        imagesByQ.value[qIndex]?.push({
          data,
          mediaType: file.type,
          filename: file.name,
        });
        count++;
      }
      return count;
    });
    if (added) scrollImagesIntoView(qIndex);
  }

  // 新增图片后把该题最新缩略图滚入可见区：粘贴/选择时即使内容已上滚，也能立刻确认成功。
  async function scrollImagesIntoView(qIndex: number) {
    await nextTick();
    const wrap = thumbsRefs.value[qIndex];
    if (!wrap) return;
    const last = (wrap.lastElementChild as HTMLElement | null) ?? wrap;
    const reduce = window.matchMedia?.("(prefers-reduced-motion: reduce)").matches;
    last.scrollIntoView({ block: "nearest", behavior: reduce ? "auto" : "smooth" });
  }

  function onFileChange(e: Event) {
    const input = e.target as HTMLInputElement;
    if (input.files) addFiles(input.files, pendingPickQ);
    input.value = "";
  }

  function removeImage(qIndex: number, index: number) {
    endOtherComposer(qIndex);
    imagesByQ.value[qIndex]?.splice(index, 1);
    attachmentAnnotations.onReplyImageRemoved(qIndex, index);
  }

  // DOM 级 drop 仅阻止默认（真正落盘走原生 onDragDropEvent，带落点坐标）。
  function onDrop(_e: DragEvent) {}

  /**
   * 落点坐标 → 命中的问题卡片索引，未命中返回 null。
   *
   * Tauri 把落点标注为 `PhysicalPosition`，但各平台底层给的单位并不一致：macOS 的
   * `draggingLocation()` 与 Linux 的 GTK 控件坐标都是逻辑像素（与 CSS 像素同尺度），只有
   * Windows 的 IDropTarget 给的是真·物理像素。所以先按平台选一种解释，再用另一种兜底——
   * 上游哪天统一了单位也不至于又只能拖到第一题。
   */
  function cardIndexAt(x: number, y: number): number | null {
    const el = document.elementFromPoint(x, y) as HTMLElement | null;
    const card = el?.closest?.(".q-card") as HTMLElement | null;
    if (card?.dataset.qIndex == null) return null;
    const idx = Number(card.dataset.qIndex);
    return Number.isNaN(idx) ? null : idx;
  }

  function questionAtPoint(x: number, y: number): number {
    if (!verticalMode.value) return current.value;
    if (scope?.layout?.value?.canvas) {
      const [cx, cy] = inboxDropPoint(x, y, scope.layout.value);
      return cardIndexAt(cx, cy) ?? current.value;
    }
    const dpr = window.devicePixelRatio || 1;
    const candidates: [number, number][] = isWindows
      ? [
          [x / dpr, y / dpr],
          [x, y],
        ]
      : [
          [x, y],
          [x / dpr, y / dpr],
        ];
    for (const [cx, cy] of candidates) {
      const idx = cardIndexAt(cx, cy);
      if (idx != null) return idx;
    }
    return current.value;
  }

  const IMAGE_EXT = /\.(png|jpe?g|gif|webp|bmp|heic|heif|tiff?|svg)$/i;

  /**
   * Attach dropped files to a question. Resolves to what became of them (dropFeedback.ts): a request that takes none,
   * files that are there already, and pictures that could not be read (and why) add nothing, and are told apart.
   */
  async function addDroppedPaths(paths: string[], qIndex: number): Promise<DropResult> {
    const result = emptyResult(paths.length);
    if (replyAttachmentsDisabled.value) return { ...result, refused: true };
    endOtherComposer(qIndex);
    const attachPaths = new Set(attachments.value.map((a) => a.path));
    await readingPictures(async () => {
      for (const path of paths) {
        if (attachPaths.has(path)) { result.duplicates++; continue; }
        const name = fileName(path);
        if (IMAGE_EXT.test(path)) {
          try {
            const data = await popupDropReadImage(path);
            const semi = data.indexOf(";");
            const mediaType = semi > 5 ? data.slice(5, semi) : "image/png";
            const images = imagesByQ.value[qIndex];
            if (images) { images.push({ data, mediaType, filename: name }); result.images++; }
          } catch (err) {
            console.error("读取拖入图片失败", path, err);
            result.failures.push(failureFrom(path, err));
          }
        } else if ((replyFilesByQ.value[qIndex] ?? []).some((f) => f.path === path)) {
          result.duplicates++;
        } else {
          const files = replyFilesByQ.value[qIndex];
          if (files) { files.push({ path, name }); result.files++; }
        }
      }
    });
    if (result.images) scrollImagesIntoView(qIndex);
    return result;
  }

  /** A standalone popup's own drop: attach, tell the user what came of it, and log it. */
  async function dropInto(paths: string[], qIndex: number, target: DropLogTarget) {
    const result = await addDroppedPaths(paths, qIndex);
    showDropNotice(describeResult(result, dropWords(), { announce: false }));
    dragLog.send({ action: "drop", paths, target, ...resultLog(result) });
  }
  /** A standalone popup turned a drop away before trying anything. */
  function ignoreDrop(reason: "busy" | "on_preview", paths: string[], target: DropLogTarget = "none") {
    showDropNotice(describeIgnored(reason, dropWords()));
    dragLog.send({ action: "drop", paths, outcome: reason, target });
  }

  function removeReplyFile(qIndex: number, index: number) {
    endOtherComposer(qIndex);
    replyFilesByQ.value[qIndex]?.splice(index, 1);
  }

  // 粘贴图片：归到当前聚焦的问题（无聚焦则归当前题 active）。
  async function onPaste(e: ClipboardEvent) {
    if (!acceptsWindowInput()) return;
    const group = scope?.group;
    // Read the clipboard while the paste is still being dispatched.
    if (noteOnGroupPage.value && group!.routePaste(e)) return;
    if (mixedSend.value && group!.routeNotePaste(e, title => {
      showDropNotice({ level: "warn", text: t("popup.drop.notAccepting", { title }) });
    })) return;
    await pasteImages(e);
  }
  async function pasteImages(e: ClipboardEvent, onRefused?: () => void) {
    const disabled = replyAttachmentsDisabled.value;
    if (disabled && !onRefused) return;
    const items = e.clipboardData?.items;
    if (!items) return;
    const files: File[] = [];
    for (let i = 0; i < items.length; i++) {
      const item = items[i];
      if (item.kind === "file" && item.type.startsWith("image/")) {
        const f = item.getAsFile();
        if (f) files.push(f);
      }
    }
    if (files.length) {
      e.preventDefault();
      if (disabled) onRefused!();
      else await addFiles(files, focusedQ.value ?? current.value);
    }
  }

  // 输入框随内容自增高（封顶 240px，超出则框内滚动）。仅展开态生效（折叠态固定 1 行）。
  function autoGrow(i: number = current.value, allowShrink = true) {
    const el = inputRefs.value[i];
    resizeTextareaToContent(el, expandedQ(i), allowShrink);
  }

  // ===== Speech follows the unified action target, not passive scroll position. =====
  const speech = useSpeech({
    active: computed(() => popupActive.value && !noteReplyDisabled.value && !wakeAsked.value),
    targetQuestion: actionQuestionIndex,
    inputByQ,
    inputRef,
    autoGrow,
  });

  // Toolbar actions are explicit question switches. Focus the owning textarea first so their
  // speech / attachment target cannot be inherited from an editor retained by passive scrolling.
  function focusQuestionAction(i: number) {
    if (speech.speechTargetQ.value !== i) speech.stopListening();
    endOtherComposer(i);
    setActive(i, false);
    focusComposer(i, true);
  }

  function focusChoiceRegion(i: number) {
    const target = verticalMode.value ? cardRefs.value[i] : sequentialAnswerRef.value;
    if (target && acceptsInput()) {
      // Standalone questions have no skip link to supply a programmatic focus target.
      target.tabIndex = -1;
      target.focus({ preventScroll: true });
    }
    return target;
  }

  function focusNavigatedAnswer(i: number) {
    if (selectOnly.value) focusChoiceRegion(i);
    else focusComposer(i, true);
  }

  function skipToQuestion() {
    if (!acceptsInput()) return;
    const i = actionQuestionIndex.value;
    const target = selectOnly.value ? focusChoiceRegion(i) : inputRefs.value[i];
    if (!target) return; // The outgoing step can be unmounted before its successor enters.
    if (!selectOnly.value) focusQuestionAction(i);
    void nextTick(() => target.scrollIntoView({ block: "nearest" }));
  }

  // textarea 聚焦/失焦：维护 focusedQ + 切当前题（聚焦即展开）；失焦且空则折叠。
  function onTextareaFocus(i: number) {
    if (speech.speechTargetQ.value !== i) speech.stopListening();
    const activation = programmaticFocusActivation;
    const manuallyActivated =
      activation?.qIndex === i ? activation.manuallyActivated : false;
    if (activation?.qIndex === i) programmaticFocusActivation = null;
    activateComposer(i, manuallyActivated);
    focusedQ.value = i;
    setActive(i, false);
    nextTick(() => autoGrow(i));
  }
  function onComposerInput(i: number, event: Event) {
    // Avoid re-running full composerGeometry layout on every keystroke when already active inline.
    if (
      composerOwnerQ.value !== i ||
      !ownerManuallyActivated.value ||
      !ownerSeenInline.value ||
      dockedComposerQ.value !== null
    ) {
      activateComposer(i);
    }
    const field = inputRefs.value[i];
    const before = field?.clientHeight;
    autoGrow(i, inputMayShrinkTextarea(event));
    if (field && before && field.clientHeight > before && field === document.activeElement
        && field.selectionEnd === field.value.length && contentRef.value?.contains(field)) {
      const root = contentRef.value;
      const { bottom } = readingViewport(root);
      const overflow = field.getBoundingClientRect().bottom - bottom;
      if (overflow > 0 && readingInsets(root).end) root.scrollTop += overflow + 8;
    }
    // What is typed may be an `@word`; the text of an input method still being composed is not looked at until it ends.
    if (!(event as InputEvent).isComposing && composingQ !== i) mention.refreshTodoMention(i, true);
  }
  // A caret that moved with the text unchanged (an arrow, Home, End, a click) never opens the list of todos an `@`
  // offers; it only keeps it on its word or lets it go.
  function onComposerKeyup(i: number, event: KeyboardEvent) {
    speech.onUserCaretMaybeMoved();
    if (!event.isComposing && composingQ !== i) mention.refreshTodoMention(i, false);
  }
  function onComposerClick(i: number) {
    activateComposer(i);
    if (composingQ !== i) mention.refreshTodoMention(i, false);
  }
  function onComposerMouseDown(i: number) {
    activateComposer(i);
    speech.onTextareaMouseDown();
  }
  function onTextareaBlur(i: number) {
    mention.closeTodoMention(i);
    rememberComposerSelection(i);
    if (focusedQ.value === i) focusedQ.value = null;
    nextTick(() => {
      settleTextareaHeightAfterBlur(inputRefs.value[i], expandedQ(i));
    });
  }

  // ===== 多题导航（纵向列表：当前题指针 + 滚动定位） =====
  function markVisited(i: number) {
    if (i >= 0 && i < visited.value.length) visited.value[i] = true;
  }

  // 第 i 题是否已完整落在视口内（含上下 16px 呼吸位）；卡片比视口还高时永远返回 false（无法完整容纳）。
  function isCardFullyVisible(i: number): boolean {
    const root = contentRef.value;
    const el = cardRefs.value[i];
    if (!root || !el) return true;
    const margin = 16;
    const rootRect = readingViewport(root);
    const elRect = el.getBoundingClientRect();
    return (
      elRect.top >= rootRect.top + margin &&
      elRect.bottom <= rootRect.bottom - margin
    );
  }

  // 第 i 题是否**完全在屏外**（整卡在视口上方或下方，一点都看不到）。用于 reveal-first：刚打开时长 message
  // 把 Q1 顶到屏外，此时点「下一个」应先把 Q1 露出来而非跳到 Q2；而只是「底部被切一点」不算屏外，可正常推进。
  function isCardOffScreen(i: number): boolean {
    const root = contentRef.value;
    const el = cardRefs.value[i];
    if (!root || !el) return false;
    const rootRect = readingViewport(root);
    const elRect = el.getBoundingClientRect();
    return (
      elRect.top >= rootRect.bottom || elRect.bottom <= rootRect.top
    );
  }

  function deactivateOffscreenComposer() {
    const i = focusedQ.value;
    if (i === null) return;
    if (
      !shouldDeactivateOffscreenComposer(
        i,
        dockedComposerQ.value,
        isCardOffScreen(i)
      )
    ) {
      return;
    }
    if (speech.speechTargetQ.value === i) speech.stopListening();
    inputRefs.value[i]?.blur();
    if (composerOwnerQ.value === i) clearComposerOwner();
  }

  // 把内容滚到最顶（scrollTop=0）：纵向模式在首题按「上一个」时用来完整露出上方 message。
  function scrollContentToTop() {
    const root = contentRef.value;
    if (!root) return;
    const reduce = window.matchMedia?.("(prefers-reduced-motion: reduce)").matches;
    root.scrollTo({ top: 0, behavior: reduce ? "auto" : "smooth" });
  }

  function returnComposerHome() {
    const i = composerOwnerQ.value;
    const root = contentRef.value;
    const anchor = i === null ? null : composerAnchorRefs.value[i];
    if (i === null || !root || !anchor) return;
    if (verticalMode.value) setActive(i, false);
    const rootRect = readingViewport(root);
    const anchorRect = anchor.getBoundingClientRect();
    const offsetTop = anchorRect.top - rootRect.top + root.scrollTop;
    const homeHeight = composerHomeHeights[i] ?? 0;
    const max = Math.max(0, root.scrollHeight - root.clientHeight);
    const top = Math.max(
      0,
      Math.min(max, offsetTop + homeHeight - rootRect.height + 16)
    );
    const reduce = window.matchMedia?.("(prefers-reduced-motion: reduce)").matches;
    returnFocusQ = i;
    activeLockUntil = Date.now() + NAV_LOCK_MS;
    root.scrollTo({ top, behavior: reduce ? "auto" : "smooth" });
    scheduleScrollWork();
  }

  // 把第 i 题滚到「顶部对齐 + 16px 呼吸位」——统一露出该题**顶部**（含末题：夹到 max 即贴底、也完整可见）。
  // 不再用比例定位（会把靠后的题只露出个顶、后续再切就卡住）。对齐顶部后阅读线不落在目标题 → 必须靠 NAV_LOCK_MS
  // 锁住 scroll-spy 到动画结束，避免 current 被抢；用户手动滚动时 scroll-spy 才重新接管。
  function scrollQuestionIntoView(i: number) {
    const root = contentRef.value;
    const el = cardRefs.value[i];
    if (!root || !el) return;
    const max = root.scrollHeight - root.clientHeight;
    if (max <= 0) return; // 内容未超视口：无可滚动空间（active 由 setActive 直接置位）
    // 已完整可见（含上下 16px 呼吸位）就**不滚动**：避免「目标题本就在屏内还硬滚一段」（用户反馈）。
    if (isCardFullyVisible(i)) return;
    const rootRect = readingViewport(root);
    const elRect = el.getBoundingClientRect();
    const offsetTop = elRect.top - rootRect.top + root.scrollTop;
    const top = Math.max(0, Math.min(max, offsetTop - 16));
    const reduce = window.matchMedia?.("(prefers-reduced-motion: reduce)").matches;
    root.scrollTo({ top, behavior: reduce ? "auto" : "smooth" });
  }

  // 设当前题：夹边界、置 active + 标记已看到；可选滚动到可见。短锁避免滚动事件回改。
  function setActive(index: number, scroll: boolean) {
    const i = Math.max(0, Math.min(index, total.value - 1));
    current.value = i;
    markVisited(i);
    if (scroll) {
      activeLockUntil = Date.now() + NAV_LOCK_MS;
      scrollQuestionIntoView(i);
    }
  }

  // 导航「整题闪一下渐隐」：提示焦点落点，上一个/下一个按钮与 ⌘[/⌘]/⌘↵ 都会触发。闪光区域为 `.q-card::before`
  // （圆角、accent 淡底，见 CSS），一次性 opacity 1→0 渐隐。
  // 用 class + 强制 reflow 重放（卡片无 :class 绑定，Vue 不会清掉）；prefers-reduced-motion 下不闪。
  function flashCard(i: number) {
    const el = cardRefs.value[i];
    if (!el) return;
    el.classList.remove("flash");
    void el.offsetWidth; // 强制 reflow，令同一题也能再次触发动画
    el.classList.add("flash");
  }

  // 跳到第 i 题（绝对索引）：置当前题 + 标记看过 + **自动聚焦该题输入框**（用户要求「切到某题就激活它的输入框」）。
  // 聚焦会触发折叠输入框展开、改变高度，故**展开后再滚动**（双 nextTick），避免用旧高度定位。全程用 NAV_LOCK_MS
  // 锁住 scroll-spy 到滚动动画结束，避免 current 被滚动事件抢走。供上一个/下一个、⌘[/⌘]、⌘↵ 复用，行为一致。
  function goToIdx(target: number) {
    const i = Math.max(0, Math.min(target, total.value - 1));
    if (
      actionQuestionIndex.value !== i ||
      (composerOwnerQ.value !== null && composerOwnerQ.value !== i)
    ) {
      speech.stopListening();
    }
    endOtherComposer(i);
    setActive(i, false); // 先置当前题、不滚动（滚动放到展开之后）
    activeLockUntil = Date.now() + NAV_LOCK_MS;
    nextTick(() => {
      focusNavigatedAnswer(i);
      nextTick(() => {
        activeLockUntil = Date.now() + NAV_LOCK_MS; // 展开后重置锁：确保覆盖此刻才开始的 smooth 滚动动画
        scrollQuestionIntoView(i);
      });
    });
  }

  function goToQuestion(index: number) {
    if (verticalMode.value) {
      goToIdx(index);
      flashCard(current.value);
      return;
    }
    if (index < 0 || index >= total.value) return;
    // Only a change of step triggers the sequential pane's after-enter focus.
    if (index === current.value) return skipToQuestion();
    slideDir.value = index < current.value ? "prev" : "next";
    speech.stopListening(); // 切题前停语音，避免回调写进旧题
    clearComposerOwner();
    nextSequentialFocusIsManual = true;
    current.value = index;
    markVisited(index);
  }

  // 旧版单题面板头部滚到顶（Message 很长时也能露出当前题）。
  function scrollHeaderIntoView() {
    const el = qHeaderRef.value;
    if (!el) return;
    const reduce = window.matchMedia?.("(prefers-reduced-motion: reduce)").matches;
    el.scrollIntoView({ block: "start", behavior: reduce ? "auto" : "smooth" });
  }

  // 旧版切题动画完成后：聚焦输入 + 校正高度 + 滚动头部到顶（新面板已挂载、高度确定）。
  function onQuestionEntered() {
    if (verticalMode.value) return;
    if (suppressNextSeqFocus) {
      suppressNextSeqFocus = false;
      autoGrow(current.value);
      scrollHeaderIntoView();
      find.value.refreshFind();
      pendingFindRevealResolve?.();
      pendingFindRevealResolve = null;
      return;
    }
    if (nextSequentialFocusIsManual) focusNavigatedAnswer(current.value);
    else focusComposerIfInitiallyVisible(current.value);
    nextSequentialFocusIsManual = false;
    autoGrow(current.value);
    scrollHeaderIntoView();
    pendingFindRevealResolve?.();
    pendingFindRevealResolve = null;
  }

  // 纵向导航统一在此闪一下：无论来自「上一个/下一个」按钮还是 ⌘[/⌘]，落点题都整题闪一次（用户要求按钮也闪）。
  function goPrev() {
    const from = actionQuestionIndex.value;
    // Previous on the first card reveals the message above it.
    if (verticalMode.value && from === 0) {
      activeLockUntil = Date.now() + NAV_LOCK_MS;
      scrollContentToTop();
      flashCard(0);
      return;
    }
    goToQuestion(from - 1);
  }

  function goNext() {
    const from = actionQuestionIndex.value;
    // Reveal a completely offscreen card before advancing beyond it.
    goToQuestion(verticalMode.value && isCardOffScreen(from) ? from : from + 1);
  }

  // 从 from 之后找第一个「未答」/「未看过」的题；无则 -1（供 ⌘↵ 智能推进）。
  function nextUnansweredAfter(from: number): number {
    for (let i = from + 1; i < total.value; i++) if (!isAnswered(i)) return i;
    return -1;
  }
  function nextUnseenAfter(from: number): number {
    for (let i = from + 1; i < total.value; i++) if (!(visited.value[i] ?? false)) return i;
    return -1;
  }

  // 纵向模式的 ⌘↵：从当前焦点向后找下一个未答题→跳过去（闪+滚入+置焦点）；后面没有未答了→已看完全部
  // 则提交，否则去下一个没看过的题继续读（推进「读完」门槛）。永不落到已答题（修「跳回已答」bug）。
  // 自由模式想留空提交：直接点底部「提交」按钮（阶段②/③ 可见）。
  function verticalSendKeyTarget(from: number, offscreen: boolean): number {
    // The current card is revealed first, unless its focused editor is already visible in the dock.
    if (shouldRevealQuestionBeforeCmdEnter(from, focusedQ.value, dockedComposerQ.value, offscreen)) return from;
    const unanswered = nextUnansweredAfter(from);
    if (unanswered >= 0) return unanswered;
    return lastSeen.value ? -1 : nextUnseenAfter(from);
  }

  function onCmdEnter() {
    const from = cmdEnterFromQ.value;
    const target = verticalSendKeyTarget(from, isCardOffScreen(from));
    if (target < 0) submit();
    else {
      goToIdx(target);
      flashCard(target);
    }
  }

  /**
   * Whether a quick-reply preset would be this question's answer (docs/specs/special-replies.md D18): the
   * question has nothing in it yet. Picked project todos go with the last question, so they answer it.
   */
  function presetFillsQuestion(i: number): boolean {
    if (isAnswered(i)) return false;
    return !(i === total.value - 1 && selectedTodos.value.length > 0);
  }

  /** How many questions a preset would answer; 0 where a free-text reply is not what is asked for. */
  function presetTargets(): number {
    if (selectOnly.value || whatsNext.value) return 0;
    return questions.value.filter((_, i) => presetFillsQuestion(i)).length;
  }

  /** `presetText` is a quick reply: it is the reply of every question that has no answer yet. */
  function collectAnswers(presetText?: string): QuestionAnswer[] {
    return questions.value.map((q, i) => {
      const answer: QuestionAnswer = {
        selectedOptions: q.predefinedOptions
          .map((o) => o.text)
          .filter((o) => (chosenByQ.value[i] ?? []).includes(o)),
        userInput: presetText && presetFillsQuestion(i) ? presetText : (inputByQ.value[i] ?? ""),
        images: imagesByQ.value[i] ?? [],
        files: (replyFilesByQ.value[i] ?? []).map((f) => f.path),
      };
      // The TODO options of a live queue (What's next, a Stop confirmation) refresh after the daemon snapshots its
      // request. Replace selected todo options with links to the items the user actually picked.
      const whatsNextTodos =
        i === 0 && liveTodoOptions.value
          ? selectedWhatsNextTodos(
              q.predefinedOptions,
              chosenByQ.value[i] ?? [],
              todos.value,
              t("popup.todos.optionPrefix"),
            ).filter((todo) => !todo.id.startsWith("wire:"))
          : [];
      if (whatsNextTodos.length) {
        const todoOptions = new Set(whatsNextTodos.map((todo) => todo.optionText));
        answer.selectedOptions = answer.selectedOptions.filter(
          (text) => !todoOptions.has(text),
        );
      }
      const picked = whatsNextTodos.length
        ? whatsNextTodos
        : i === total.value - 1 && todoChipsEnabled.value ? selectedTodos.value : [];
      if (picked.length) {
        answer.todoIds = picked.map((todo) => todo.id);
        // The origin Mac resolves remote picks and writes the links once.
        if (!isRemote.value) {
          const tasks = picked.map((todo) =>
            t("popup.todos.mergeLine", { text: todoLink(todo.text, todo.id) })
          );
          answer.userInput = (whatsNextTodos.length ? [...tasks, answer.userInput.trim()] : [answer.userInput, ...tasks])
            .filter((part) => part.trim())
            .join("\n\n");
        }
      }
      return answer;
    });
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
    annotations.commitAnnotationDraft();
    const notes = annotations.annotationPayload();
    const attNotes = attachmentAnnotations.serialize();
    const answers: QuestionAnswer[] = questions.value.map((q, i) => ({
      selectedOptions: q.predefinedOptions
        .map((o) => o.text)
        .filter((o) => (chosenByQ.value[i] ?? []).includes(o)),
      userInput: inputByQ.value[i] ?? "",
      images: imagesByQ.value[i] ?? [],
      files: (replyFilesByQ.value[i] ?? []).map((f) => f.path),
    }));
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
    annotations.commitAnnotationDraft();
    const notes = annotations.annotationPayload();
    const attNotes = attachmentAnnotations.serialize();
    const answers: QuestionAnswer[] = questions.value.map((q, i) => ({
      selectedOptions: q.predefinedOptions
        .map((o) => o.text)
        .filter((o) => (chosenByQ.value[i] ?? []).includes(o)),
      userInput: inputByQ.value[i] ?? "",
      images: imagesByQ.value[i] ?? [],
      files: (replyFilesByQ.value[i] ?? []).map((f) => f.path),
    }));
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

  /** Sends the popup. A template binds this straight to `@click`, so it must not take the event as an argument. */
  function submit() {
    if (mixedSend.value) return requestSendIntent(defaultSendIntent());
    if (picturesPending.value) return;
    if (isNote.value) {
      if (showWakeConfirm.value || submitting.value) return;
      annotations.commitAnnotationDraft();
      if (noteAction.value === "wake") {
        submissionError.value = null;
        showWakeConfirm.value = true;
        return;
      }
    }
    return submitWith();
  }

  function confirmWake() {
    if (!showWakeConfirm.value) return;
    dismissWakeConfirm();
    if (noteAction.value !== "received") return submitWith(undefined, noteAction.value === "wake");
  }

  /** How the host words a request that has been answered or taken back already (`popup_inbox.rs`). */
  const NO_LONGER_PENDING = "no longer pending";

  async function submitWith(presetText?: string, wake?: boolean,
    mixed?: { kind: "note" } | { kind: "ask"; intent: SendIntent }): Promise<SubmitResult> {
    if (submitting.value || !canSubmit.value) return "skipped";
    scope?.clearBatchError?.();
    if (noteReplyDisabled.value && hasAnyContent.value) {
      submissionError.value = noteUnavailable;
      return "unavailable";
    }
    submitting.value = true;
    if (!mixed) scope?.sending?.();
    submissionError.value = null;
    try {
      // A todo marked done a moment ago is completed now rather than when its second is up: the window may close first.
      todoActions.flushTodoCompletes();
      // A note still being typed goes out with the answer rather than being lost (Send was clicked, not Enter).
      annotations.commitAnnotationDraft();
      const notes = annotations.annotationPayload();
      const attNotes = attachmentAnnotations.serialize();
      const acknowledge = isNote.value && !hasAnyContent.value;
      const submission = acknowledge
        ? noteAcknowledgement(request.value!)
        : {
            answers: collectAnswers(presetText),
            directive: mixed?.kind === "ask"
              ? mixed.intent.kind === "answer" ? undefined : mixed.intent.directive
              : quickReply.quickReplyDirective.value,
            ...(notes.length > 0 ? { annotations: notes } : {}),
            ...(attNotes.length > 0 ? { attachmentAnnotations: attNotes } : {}),
          };
      await submitPopup(submission, scope?.requestId, wake);
      return "sent";
    } catch (error) {
      submitting.value = false;
      if (isNote.value && error === "needsWake") {
        updateNoteReplyMode("wake");
        // On a group page the page asks, once, for all of its notes (H9).
        if (mixed) submissionError.value = t("popup.note.mixedNeedsWake");
        else if (!noteOnGroupPage.value) showWakeConfirm.value = true;
        return "needsWake";
      }
      if (isNote.value && error === "unavailable") {
        updateNoteReplyMode("off");
        submissionError.value = noteUnavailable;
        return "unavailable";
      }
      // A note of a page that was handled elsewhere in the meantime is no failure: its card leaves by itself (H7).
      const ended = isNote.value && String(error).includes(NO_LONGER_PENDING);
      if (!(ended && noteOnGroupPage.value)) submissionError.value = formatSubmissionError(error);
      return ended ? "ended" : "failed";
    }
  }

  const selectedConfirmChoice = computed(() =>
    confirmChoiceIndex.value === null
      ? null
      : confirmRequest.value?.choices[confirmChoiceIndex.value] ?? null
  );
  const confirmInput = computed(() => confirmRequest.value?.presentation.input ?? null);
  const showConfirmInput = computed(() => {
    const input = confirmInput.value;
    const selectedId = selectedConfirmChoice.value?.id;
    if (!input || !selectedId) return false;
    return (
      Boolean(input.alwaysVisible) ||
      selectedId === input.visibleWhenActionId ||
      Boolean(input.visibleWhenActionIds?.includes(selectedId))
    );
  });
  const confirmCanSubmit = computed(
    () => confirmChoiceIndex.value !== null && !submitting.value && remoteBodyReady.value
  );
  const confirmDetailHtml = computed(() =>
    confirmRequest.value?.detail.bodyMd
      ? renderMarkdown(confirmRequest.value.detail.bodyMd, codeCopyLabels.value)
      : ""
  );
  const confirmToolName = computed(
    () =>
      confirmRequest.value?.context.find((field) => field.id === "tool")?.value ??
      "Tool"
  );

  // ===== 前缀档位选择器（D51）=====
  // 同 group 的 choices 是同一动作的不同泛化档位：折叠成一行展示，所有 group 共享
  // 一个档位选择器；提交仍然走被选中 choice 的 wire index，协议零改动。
  const confirmVariantLevel = ref(0);

  const confirmVariantGroups = computed(() => {
    const groups = new Map<
      string,
      {
        level: number;
        index: number;
        levelLabel: string;
        segmentLabel: string;
        recommended: boolean;
      }[]
    >();
    (confirmRequest.value?.choices ?? []).forEach((choice, index) => {
      const variant = choice.variant;
      if (!variant) return;
      const list = groups.get(variant.group) ?? [];
      list.push({
        level: variant.level,
        index,
        levelLabel: variant.levelLabel,
        segmentLabel: variant.segmentLabel || variant.levelLabel,
        recommended: variant.recommended,
      });
      groups.set(variant.group, list);
    });
    for (const list of groups.values()) list.sort((a, b) => a.level - b.level);
    return groups;
  });

  // 选择器档位（标签取第一个 group；各 group 的阶梯由 Hook 端保证一致）。
  const confirmVariantLevels = computed(() => {
    const first:
      | {
          level: number;
          levelLabel: string;
          segmentLabel: string;
          recommended: boolean;
        }[]
      | undefined =
      confirmVariantGroups.value.values().next().value;
    return first && first.length > 1
      ? first.map((entry) => ({
          level: entry.level,
          label: entry.segmentLabel,
          prefixLabel: entry.levelLabel,
          recommended: entry.recommended,
        }))
      : [];
  });

  const confirmVariantRecommendedLevel = computed(
    () =>
      confirmVariantLevels.value.find((entry) => entry.recommended)?.level ??
      confirmVariantLevels.value[0]?.level ??
      0,
  );

  // 展示行：普通 choice 原样一行；每个 group 在其首个 choice 的位置折叠为一行，
  // 行内容（label/description/wire index）跟随当前档位。
  const confirmRows = computed(() => {
    const choices = confirmRequest.value?.choices ?? [];
    const rows: { index: number; choice: ConfirmChoice; group?: string }[] = [];
    const seen = new Set<string>();
    choices.forEach((choice, index) => {
      const variant = choice.variant;
      if (!variant) {
        rows.push({ index, choice });
        return;
      }
      if (seen.has(variant.group)) return;
      seen.add(variant.group);
      const entries = confirmVariantGroups.value.get(variant.group) ?? [];
      const active =
        entries.find((entry) => entry.level === confirmVariantLevel.value) ??
        entries[0];
      if (active) {
        rows.push({ index: active.index, choice: choices[active.index], group: variant.group });
      }
    });
    return rows;
  });

  function selectConfirmVariantLevel(level: number) {
    if (submitting.value || level === confirmVariantLevel.value) return;
    const previousGroup = selectedConfirmChoice.value?.variant?.group;
    confirmVariantLevel.value = level;
    // 已选中某个档位行时，选中项跟随切到同组的新档位。
    if (previousGroup) {
      const entries = confirmVariantGroups.value.get(previousGroup) ?? [];
      const target = entries.find((entry) => entry.level === level);
      if (target) confirmChoiceIndex.value = target.index;
    }
  }

  // ===== In-page find (⌘/Ctrl+F) — see docs/specs/popup-find.md =====
  const confirmChoiceTexts = computed(() =>
    confirmRows.value.map((row) => {
      const d = row.choice.description?.trim();
      return d ? `${row.choice.label}\n${d}` : row.choice.label;
    }),
  );
  const confirmTitle = computed(() => confirmRequest.value?.title ?? "");
  const confirmSummary = computed(
    () => confirmRequest.value?.detail.summary ?? "",
  );
  const confirmBodyText = computed(
    () => confirmRequest.value?.detail.bodyMd ?? "",
  );

  async function revealQuestionForFind(index: number): Promise<void> {
    const i = Math.max(0, Math.min(index, total.value - 1));
    if (verticalMode.value) {
      setActive(i, true);
      await nextTick();
      return;
    }
    if (i === current.value) {
      scrollHeaderIntoView();
      await nextTick();
      return;
    }
    speech.stopListening();
    clearComposerOwner();
    suppressNextSeqFocus = true;
    nextSequentialFocusIsManual = false;
    slideDir.value = i > current.value ? "next" : "prev";
    current.value = i;
    markVisited(i);
    await new Promise<void>((resolve) => {
      pendingFindRevealResolve = resolve;
      window.setTimeout(() => {
        if (pendingFindRevealResolve === resolve) {
          pendingFindRevealResolve = null;
          resolve();
        }
      }, 400);
    });
  }

  const noteFind = scope?.noteFind;
  const findParticipant = {
    isConfirm,
    confirmRequest,
    messageText,
    viewSource,
    attachments,
    questions: computed(() => isNote.value ? [] : questions.value),
    questionAsMessage,
    liveTodoOptions,
    todoPrefix: computed(() => t("popup.todos.optionPrefix")),
    confirmChoiceTexts,
    confirmTitle,
    confirmSummary,
    confirmToolName,
    confirmBodyText,
    currentQ: current,
    verticalMode,
    revealQuestion: revealQuestionForFind,
    previewOpen: noteFind ? noteFind.previewOwned : attach.previewOpen,
    previewKey: computed(() => attach.previewOpen.value ? attach.previewKey.value : null),
    prefix: findPrefix,
  };
  const localFind = noteFind ? null : usePopupFind({ ...findParticipant, contentRef, active: popupActive });
  const find = noteFind ? noteFind.session : shallowRef(localFind!);
  if (noteFind) {
    const leave = noteFind.join(createFindParticipant(scope.requestId, findParticipant));
    // A surviving question can move to a different visit without reinitializing its core.
    watch(contentRef, setupQuestionObserver, { flush: "post" });
    onBeforeUnmount(() => {
      leave();
      noteFind.session.value.registerAttachmentFind(scope.requestId, null);
    });
  }

  function registerAttachmentFind(adapter: AttachmentFindAdapter) {
    if (noteFind) {
      const owner = scope.requestId;
      const session = noteFind.session.value;
      session.registerAttachmentFind(owner, adapter);
      return () => session.registerAttachmentFind(owner, null);
    }
    localFind!.registerAttachmentFind(adapter);
    return () => localFind!.registerAttachmentFind(null);
  }

  const nativePreviewBlocked = computed(
    () =>
      !popupActive.value ||
      !!(scope?.nativePreviewBlocked ?? scope?.blocked)?.value ||
      showCancelConfirm.value ||
      showConfirmCloseWarning.value ||
      wakeAsked.value ||
      submitting.value,
  );

  // Inline session history above the current request (local HistoryEntry or remote Mac SessionExchange),
  // sharing the window's right-side AttachmentPreviewPanel.
  const sessionHistory = usePopupSessionHistory({
    requestId: computed(() => scope?.requestId ?? request.value?.id ?? confirmRequest.value?.id ?? ""),
    createdAtMs,
    isRemote,
    remoteHostId,
    popupActive,
    projectPath,
    layout: scope?.preview,
    mayCancelPreviewRead: scope?.mayCancelPreviewRead,
    nativePreviewBlocked,
    submitWithBareEnter,
    dispatchNativePreview: scope?.dispatchNativePreview,
    registerNativePreviewSync: scope?.nativePreviewSync,
    find,
    registerAttachmentFind,
    refreshFind: () => find.value.refreshFind(),
    currentPreviewOpen: attach.previewOpen,
    onActivatePreview: () => {
      if (attach.previewOpen.value) attach.stopPreview(true);
    },
    onDraggingOutChange: (dragging) => {
      attach.draggingOut.value = dragging;
    },
  });

  const combinedPreviewOpen = computed(() => attach.previewOpen.value || sessionHistory.previewOpen.value);
  const combinedPreviewLayout = computed(() =>
    sessionHistory.previewOpen.value ? sessionHistory.previewLayout.value : attach.previewLayout.value,
  );
  const combinedPreviewTransition = computed(() =>
    sessionHistory.previewOpen.value ? sessionHistory.previewTransition.value : attach.previewTransition.value,
  );
  function stopAnyPreview(finalizing = false) {
    if (sessionHistory.previewOpen.value) sessionHistory.stopPreview(finalizing);
    if (attach.previewOpen.value) attach.stopPreview(finalizing);
  }
  function resizeAnyPreview(mainExtent: number, finished = true) {
    if (sessionHistory.previewOpen.value) sessionHistory.resizePreview(mainExtent, finished);
    else attach.resizePreview(mainExtent, finished);
  }
  function handleAnyAttachmentKey(event: KeyboardEvent): boolean {
    if (sessionHistory.previewOpen.value && sessionHistory.handleAttachmentKey(event)) return true;
    return attach.handleAttachmentKey(event);
  }

  function noteFindInteraction(event: Event) {
    if (!acceptsInput() || showCancelConfirm.value || showConfirmCloseWarning.value) return;
    find.value.noteFindInteraction(event);
  }

  // The annotation editor and list are modal: the quick-reply menu stays shut while one is open.
  const annotationModalOpen = ref(false);

  // ===== Complete, delete and add on every todo list of the page (docs/specs/todo-list-actions.md) =====
  const todoActions = useTodoActions({
    projectPath,
    todos,
    applyTodos,
    loadTodos,
    unpick: unpickTodo,
    hasTodoList,
    expandList: () => {
      todosOpen.value = true;
    },
    revealAddedTodo: () => {
      todosOpen.value = true;
      if (liveTodoOptions.value && todos.value.length > LIVE_TODO_COLLAPSED_COUNT) {
        liveTodosExpanded.value = true;
        applyTodos(todos.value);
      }
    },
    contentEl: contentRef,
    openTodosWindow,
    submitWithBareEnter,
    findActive: computed(() => find.value.findActive.value),
    speechTaken: (e) =>
      speech.speechSupported.value &&
      !!speech.speechShortcut.value &&
      matchShortcut(e, speech.speechShortcut.value),
    insertNewline: insertNewlineInFocusedTextarea,
    submitting,
    remoteRequestId: computed(() => (isRemote.value ? (scope?.requestId ?? request.value?.id ?? null) : null)),
  });

  // The navbar's todo shortcut. A local popup opens the Todos window for its project. A remote popup's project lives
  // on the origin Mac; when todo sync joins it with a project of this Mac (the same repository) the shortcut opens
  // this Mac's Todos window on it. Otherwise it is the one of ⌘T: the todo list the page itself shows (the section or
  // the live queue), offered only while the page has such a list.
  const todosShortcutAvailable = computed(
    () => !isRemote.value || remoteTodosProject.value !== null || hasTodoList.value,
  );
  async function onTodosShortcut() {
    if (!isRemote.value) {
      openTodosWindow();
      return;
    }
    if (await openRemoteTodosWindow()) return;
    await todoActions.focusTodoAdd();
  }

  // ===== Quick-reply menu in the footer (docs/specs/special-replies.md D19–D21) =====
  const quickReply = useQuickReply({
    request,
    isConfirm,
    armed: armedDirective,
    findActive: () => find.value.findActive.value,
    speechTaken: (e) =>
      speech.speechSupported.value &&
      !!speech.speechShortcut.value &&
      matchShortcut(e, speech.speechShortcut.value),
    suspended: () =>
      !acceptsInput() ||
      isNote.value ||
      mixedPageSending.value ||
      showCancelConfirm.value ||
      showConfirmCloseWarning.value ||
      annotationModalOpen.value,
    presetTargets,
    sendPreset: async (text) => {
      if (mixedSend.value) {
        const directive = quickReply.quickReplyDirective.value;
        requestSendIntent({ kind: "preset", text, ...(directive ? { directive: { ...directive } } : {}) });
        return;
      }
      await submitWith(text);
    },
    openManage: () => {
      openSettings("popup#quick-replies").catch(() => {});
    },
  });

  // ===== Unified `@` mention: Agent sessions + project todos (docs/specs/todo-collaboration.md D9, docs/specs/agent-refs.md §6.3) =====
  const mention = useTodoMention({
    todos,
    loadAgents: () => {
      if (isRemote.value && !remoteHostId.value) return Promise.resolve([]);
      return agentMentionList(isRemote.value ? remoteHostId.value : null);
    },
    currentSessionId: agentSessionId,
    available: () =>
      acceptsInput() &&
      !isConfirm.value &&
      !noteReplyDisabled.value &&
      !wakeAsked.value &&
      !showCancelConfirm.value &&
      !showConfirmCloseWarning.value &&
      !annotationModalOpen.value &&
      !quickReply.quickReplyOpen.value,
    field: (q) => inputRefs.value[q] ?? null,
  });

  // ===== Notes on passages of the Agent's text (docs/specs/message-annotations.md) =====
  // What can carry notes: the Message; or, with no Message text and a single question, that question's text, which is
  // then the body of the request (D6). Files attached to the Message are not words a note can refer to, so they do not
  // make a Message of their own (spec D2, 2026-11-16): the question is still the body, and with files it is shown as
  // the Message above them (`questionAsMessage`). Several questions, What's next and anything the daemon did not mark
  // `annotatable` (confirm cards, IM-only answers, strict choice) offer none.
  const annotationTarget = computed<AnnotationTarget | null>(() => {
    // The daemon never marks a note `annotatable`: its fallback form would invite a popup from before notes to write on
    // it. A note offers annotations because it is a note; its live reply mode decides whether they can be written.
    if (isConfirm.value || (!isNote.value && !request.value?.annotatable)) return null;
    if (messageText.value.trim() !== "") return "message";
    if (whatsNext.value || questions.value.length !== 1) return null;
    return questions.value[0].message?.trim() ? "question" : null;
  });
  const annotationRootEl = shallowRef<HTMLElement | null>(null);
  const annotations = useAnnotations({
    target: annotationTarget,
    annotationRootEl,
    attachmentCount: (): number => attachmentAnnotations.attachmentAnnotationCount.value,
    submitWithBareEnter,
    insertNewline: insertNewlineInFocusedTextarea,
    suspended: () =>
      !ordinaryInput() ||
      noteReplyDisabled.value ||
      wakeAsked.value ||
      showCancelConfirm.value ||
      showConfirmCloseWarning.value ||
      quickReply.quickReplyOpen.value,
    modalOpen: annotationModalOpen,
    keepDraftOnSuspend: () => isNote.value,
  });
  const attachmentAnnotationsEnabled = computed(
    () => !isConfirm.value && !noteReplyDisabled.value && (isNote.value || !!request.value?.annotatable),
  );
  const attachmentAnnotations = useAttachmentAnnotations({
    enabled: attachmentAnnotationsEnabled,
    messageAnnotationCount: () => annotations.annotationNotes.value.length,
    onOpenTarget: (target) => {
      if (target.kind === "attachment") {
        const idx =
          target.index !== undefined
            ? target.index
            : target.path
              ? attachments.value.findIndex((f) => f.path === target.path)
              : -1;
        if (idx >= 0) attach.openAttachment(idx);
      } else if (target.kind === "linkedFile") {
        attach.openLinkedFile(target.path);
      } else if (target.kind === "replyImage" && target.imageIndex !== undefined) {
        attach.openReplyImage(target.questionIndex, target.imageIndex);
      } else if (target.kind === "inlineHtml") {
        const el = document.querySelector<HTMLElement>(`[data-html-block-index="${target.blockIndex}"]`);
        const source = el?.querySelector("pre code")?.textContent ?? el?.querySelector("pre")?.textContent ?? "";
        if (el && source) {
          attach.activateBlock({
            id: el.dataset.blockId || `inline-html-${target.blockIndex}`,
            kind: "html",
            title: target.label || t("common.htmlPreview.title"),
            language: "html",
            text: source,
            blockIndex: target.blockIndex,
            htmlPreview: htmlPreviewOf(el),
          });
        }
      }
    },
  });
  // Body and attachment annotations count as content without filling a question or satisfying strict choice.
  const hasAnyContent = computed(() => hasAnyAnswer.value || annotations.hasAnnotations.value ||
    attachmentAnnotations.hasAttachmentAnnotations.value ||
    (isNote.value && !!annotations.annotationEditor.value?.draft.trim()));
  const discardReady = ref(false);
  const hasTodoDraft = computed(
    () => !!todoActions.todoDraft.value.trim() || todoActions.todoAttachments.hasAttachments.value,
  );
  const discardSummary = computed<DiscardSummary>(() => {
    const { answers, selectedTodos } = discardedSelections(questions.value, inputByQ.value, chosenByQ.value, todoChosenIds.value);
    const editor = annotations.annotationEditor.value;
    return {
      noteReplies: isNote.value ? answers : 0,
      answers: isNote.value ? 0 : answers,
      annotations:
        annotations.annotationNotes.value.length +
        attachmentAnnotations.attachmentAnnotationCount.value +
        (editor?.id === null && editor.draft.trim() ? 1 : 0),
      images: imagesByQ.value.reduce((count, images) => count + images.length, 0),
      files: replyFilesByQ.value.reduce((count, files) => count + files.length, 0),
      selectedTodos: selectedTodos + Number(hasTodoDraft.value),
      armedDirectives: quickReply.quickReplyDirective.value ? 1 : 0,
    };
  });
  const noteAction = computed(() => {
    if (!hasAnyContent.value) return "received";
    if (noteReplyDisabled.value) return "unavailable";
    return noteReplyMode.value === "wake" ? "wake" : "interject";
  });
  // A note's reply is its one question's answer: words, a picture or a file. (A note on a passage is content, but not a reply.)
  const noteReplyFilled = computed(() => isAnswered(0));
  /** Empty the reply (words, pictures, files); the notes on passages stay. */
  function clearNoteReply() {
    if (speech.listening.value && speech.speechTargetQ.value === 0) speech.stopListening();
    inputByQ.value[0] = "";
    imagesByQ.value[0] = [];
    replyFilesByQ.value[0] = [];
    attachmentAnnotations.clearReplyImagesForQuestion(0);
    nextTick(() => autoGrow(0));
  }
  function clearUnavailableReply() {
    clearNoteReply();
    annotations.resetAnnotations();
    attachmentAnnotations.reset();
    submissionError.value = null;
  }
  function focusNoteReply() {
    focusQuestionAction(0);
    const field = inputRefs.value[0];
    if (field) field.setSelectionRange(field.value.length, field.value.length);
    nextTick(() => autoGrow(0));
  }
  /**
   * A dictation action on a mixed page stops a running recording before focusing another editor. Native events have no
   * session ID, so starting again takes a separate action. Note-only pages use claimSpeech to stop the previous card
   * before starting the next. A single card toggles its own recording.
   */
  function toggleSpeechHere(question?: number) {
    const group = scope?.group;
    // With a pending probe or an unsupported platform, the key stays inert for this editor as on a single card.
    // A card held onscreen by a batch cannot start dictation once its request ends.
    if (group?.mixedPage.value && (group.stopSpeech() || !speech.speechSupported.value || !group.speechPending())) return;
    if (!canDictate.value) return;
    if (question !== undefined) focusQuestionAction(question);
    if (!speech.listening.value && scope) group?.claimSpeech(scope.requestId);
    speech.toggleSpeech();
  }
  watch(noteReplyDisabled, off => {
    if (off) { dismissWakeConfirm(); speech.stopListening(); }
  });
  watch(acceptsInput, active => { if (!active) dismissWakeConfirm(); });
  watch(noteOnGroupPage, grouped => { if (grouped) dismissWakeConfirm(); });
  watch(pageCancelCovered, covered => { if (covered) speech.stopListening(); });
  // What an abandoned ask of the same session and question left (docs/specs/popup-draft-on-cancel.md D6/D7); it fills
  // only what is still empty, so it never takes anything the user has typed since the card came up.
  const draftLoad = useDraftLoad({
    questions,
    chosenByQ,
    inputByQ,
    imagesByQ,
    replyFilesByQ,
    restoreNotes: annotations.restoreAnnotations,
    restoreAttachmentAnnotations: (groups) =>
      attachmentAnnotations.hasAttachmentAnnotations.value
        ? 0
        : attachmentAnnotations.restoreFromGroups(groups),
    growInput: (index) => autoGrow(index),
  });
  // The source view swaps the text under the notes; they look for their passages in the new one.
  watch(viewSource, () => void nextTick(annotations.reapplyAnnotations));

  function startPermissionDiffEnrichment() {
    const edit = permissionEdit.value;
    const id = confirmRequest.value?.id;
    if (!edit || !id || edit.operation.type === "unsupported") return;
    permissionDiffLoading.value = true;
    perfMarkFe("permission_diff.worker_start");
    void enrichPermissionDiff(id)
      .then((model) => {
        if (confirmRequest.value?.id === id && model.requestId === id) {
          permissionDiff.value = model;
        }
      })
      .catch(() => {})
      .finally(() => {
        if (confirmRequest.value?.id === id) permissionDiffLoading.value = false;
      });
  }

  function selectConfirmChoice(index: number) {
    if (!submitting.value) confirmChoiceIndex.value = index;
  }

  async function submitConfirm() {
    if (!confirmCanSubmit.value || confirmChoiceIndex.value === null) return;
    submitting.value = true;
    scope?.sending?.();
    submissionError.value = null;
    const comment = showConfirmInput.value
      ? confirmComment.value.slice(0, confirmInput.value?.maxChars ?? 1000)
      : null;
    try {
      await submitConfirmAction(confirmChoiceIndex.value, comment || null, scope?.requestId);
    } catch (error) {
      submissionError.value = formatSubmissionError(error);
      submitting.value = false;
    }
  }

  // The close / Cancel action of this request alone. In the merged window it must never reach the window's own
  // confirmation, which offers to cancel every pending request (see requestWindowClose).
  function requestConfirmClose() {
    if (!submitting.value) showConfirmCloseWarning.value = true;
  }

  function dismissConfirmCloseWarning() {
    showConfirmCloseWarning.value = false;
  }

  async function confirmCloseAndDeny() {
    const req = confirmRequest.value;
    if (!req || submitting.value) return;
    const index = req.choices.findIndex((choice) => choice.id === req.dismissActionId);
    if (index < 0) return;
    confirmChoiceIndex.value = index;
    showConfirmCloseWarning.value = false;
    await submitConfirm();
  }

  // 取消入口：有回答时二次确认，否则直接取消。只作用于本请求；合并窗口里同样如此。
  function requestCancel() {
    if (mixedSend.value) return scope!.cancelPage!();
    if (submitting.value) return;
    if (hasAnyContent.value) {
      showCancelConfirm.value = true;
    } else {
      doCancel();
    }
  }

  async function doCancel() {
    if (submitting.value) return;
    submitting.value = true;
    scope?.sending?.();
    submissionError.value = null;
    showCancelConfirm.value = false;
    try {
      todoActions.flushTodoCompletes();
      if (request.value?.async) await submitPopup(noteAcknowledgement(request.value), scope?.requestId);
      else await cancelPopup(scope?.requestId);
    } catch (error) {
      submissionError.value = formatSubmissionError(error);
      submitting.value = false;
    }
  }

  function dismissCancelConfirm() {
    showCancelConfirm.value = false;
  }

  // ⌘/Ctrl+W closes the window. A standalone popup holds a single request, so that is the request's own cancel /
  // close. The merged window holds many: its page asks which of them to cancel (spec D10), whereas the Cancel button
  // only ever cancels the request it sits under.
  function requestWindowClose() {
    if (scope) { scope.close(); return; }
    if (isConfirm.value) requestConfirmClose();
    else requestCancel();
  }

  // 仅「纯」⌘/Ctrl（未叠加 Shift/Option）才算命中快捷键修饰键：例如 Cmd+Shift（截屏）下
  // 再按 1–9 不会命中选项快捷键，故此时不应高亮。
  function onlyCmdHeld(e: KeyboardEvent): boolean {
    return primaryModifierPressed(e) && !e.shiftKey && !e.altKey;
  }

  /** Insert a newline at the caret of the focused textarea (enter-submit mode). */
  function insertNewlineInFocusedTextarea(): void {
    const el = document.activeElement;
    if (!(el instanceof HTMLTextAreaElement)) return;
    const start = el.selectionStart ?? el.value.length;
    const end = el.selectionEnd ?? start;
    const value = el.value;
    const next = value.slice(0, start) + "\n" + value.slice(end);
    // Prefer native input setter so Vue v-model picks up the change.
    const proto = Object.getOwnPropertyDescriptor(
      HTMLTextAreaElement.prototype,
      "value"
    );
    proto?.set?.call(el, next);
    el.dispatchEvent(new Event("input", { bubbles: true }));
    const caret = start + 1;
    el.setSelectionRange(caret, caret);
  }

  // ⌘/Ctrl 按下/松开 → 切换 cmdHeld（驱动快捷键 Badge 高亮）。窗口失焦时复位，避免卡住。
  function onKeyup(e: KeyboardEvent) {
    if (!acceptsWindowInput()) return;
    cmdHeld.value = onlyCmdHeld(e);
  }
  function onWindowBlur() {
    cmdHeld.value = false;
  }

  function onKeydown(e: KeyboardEvent): boolean {
    if (!acceptsWindowInput()) return false;
    handleWindowKeydown(e);
    return true;
  }

  function handleWindowKeydown(e: KeyboardEvent) {
    const group = scope?.group;
    const onPage = noteOnGroupPage.value;
    const mod = primaryModifierPressed(e);
    cmdHeld.value = onlyCmdHeld(e);
    if (!isConfirm.value && (e.isComposing || e.keyCode === 229)) return;
    if (wakeAsked.value) {
      if (e.key === "Enter" && cmdHeld.value) {
        e.preventDefault();
        if (e.repeat) return;
        if (onPage) group!.confirmWake();
        else confirmWake();
      } else if (e.key === "Escape") {
        e.preventDefault();
        if (onPage) group!.dismissWake();
        else dismissWakeConfirm();
      } else if (mod && e.key.toLowerCase() === "w") {
        e.preventDefault();
        requestWindowClose();
      }
      return;
    }
    // Keys typed into the box of a todo's thread beside the message are that box's: its Enter sends the note, not the answer.
    if (todoPanelOwnsKey(e)) return;
    // While the todos an `@` offers are listed, ↑ ↓ Enter Tab and Esc choose among them and nothing else.
    if (mention.handleTodoMentionKeydown(e)) return;
    // The todo list's keys (⌘T = add a todo; Enter / Esc typed into the add row) go before find and every business
    // shortcut — an Enter meant for the add row must never send an answer or approve a permission card.
    // The quick-reply menu (⌘K) is modal and goes before it: while it is open ⌘T must not reach past it.
    // An annotation list or editor (focus inside it) is modal too, and goes before both: neither may open on top of it.
    if (!showCancelConfirm.value && !showConfirmCloseWarning.value) {
      const handled = mixedSend.value ? group!.routeKey(e)
        : (onPage && group!.routeKey(e)) || annotations.handleAnnotationKeydown(e);
      if (handled) return;
    }
    if (!showCancelConfirm.value && !showConfirmCloseWarning.value && quickReply.handleQuickReplyKeydown(e)) return;
    if (!showCancelConfirm.value && !showConfirmCloseWarning.value && todoActions.handleTodoKeydown(e)) return;
    // In-page find (⌘/Ctrl+F, Esc while open, ⌘G, …) goes before business shortcuts.
    if (!showCancelConfirm.value && !showConfirmCloseWarning.value && find.value.handleFindKeydown(e)) return;
    if (e.key === "Enter" && !e.metaKey && !e.ctrlKey && !e.altKey && !e.shiftKey
        && (e.target as Element | null)?.closest?.(".markdown-body button, .markdown-body a[data-local-file], .ng-reply button, .footer button, .confirm-overlay button, .inbox-sidebar button, .inbox-row-menu, .asp-popover, .attachment-preview button, .attachment-preview a, .thumb-preview")) return;
    if (isConfirm.value) {
      if (e.key === "Escape") {
        e.preventDefault();
        if (showConfirmCloseWarning.value) dismissConfirmCloseWarning();
        else requestConfirmClose();
        return;
      }
      if (e.key === "Enter") {
        if (e.isComposing || (e as KeyboardEvent & { keyCode?: number }).keyCode === 229) {
          return;
        }
        const anyMod = e.metaKey || e.ctrlKey || e.shiftKey || e.altKey;
        const isPrimarySendMod = mod && !e.shiftKey && !e.altKey;
        const shouldSubmit = submitWithBareEnter.value ? !anyMod : isPrimarySendMod;
        if (shouldSubmit) {
          e.preventDefault();
          void submitConfirm();
          return;
        }
        // Non-submit Enter (bare in cmdEnter mode, or mod+Enter in enter mode): no special
        // confirm UI for newlines — just ignore.
        if (submitWithBareEnter.value && anyMod) {
          e.preventDefault();
        }
        return;
      }
      if (mod && (e.key === "w" || e.key === "W")) {
        e.preventDefault();
        if (Date.now() >= appearGuardUntil) requestWindowClose();
        return;
      }
      if (mod && e.key >= "1" && e.key <= "9") {
        // 快捷键按展示行计数（档位 group 折叠为一行，D51）。
        const row = confirmRows.value[Number(e.key) - 1];
        if (row) {
          e.preventDefault();
          selectConfirmChoice(row.index);
        }
        return;
      }
      return;
    }
    // 录音中按 Esc：结束本次语音输入（不关闭弹窗）。
    if (e.isComposing || e.keyCode === 229) return;
    if (e.key === "Escape" && (speech.stopListening() || ((onPage || mixedSend.value) && group!.stopSpeech()))) {
      e.preventDefault();
      return;
    }
    // On a note group page the attachment keys go to the card they are for.
    const attachmentKey = (event: KeyboardEvent) => onPage || mixedSend.value
      ? group!.routeAttachmentKey(event) : handleAnyAttachmentKey(event);
    if (e.key === "Escape" && attachmentKey(e)) return;
    // Esc in the reply field being typed in only leaves the field (it never closes the window).
    if (e.key === "Escape" && (scope?.groupKind === "note" || mixedSend.value) && group!.escapeKey(e)) return;
    if (e.key === "Enter" && (e.target as Element | null)?.closest(".attachment, .thumb-preview, .thumb-cloud-action, .thumb .remove, .attachment-saved-notice button, .attachment-browser-error button, .attachment-preview button, .attachment-preview a")) {
      if (attachmentKey(e)) return;
      if (!e.metaKey && !e.ctrlKey && !e.altKey && !e.shiftKey) return;
    }
    if (e.key === "Enter") {
      // IME composing: never treat Enter as submit (matches todo add input).
      if (e.isComposing || (e as KeyboardEvent & { keyCode?: number }).keyCode === 229) {
        return;
      }
      const anyMod = e.metaKey || e.ctrlKey || e.shiftKey || e.altKey;
      const isPrimarySendMod = mod && !e.shiftKey && !e.altKey; // pure ⌘/Ctrl+Enter
      const shouldSubmit = submitWithBareEnter.value
        ? !anyMod
        : isPrimarySendMod;
      const shouldNewline =
        submitWithBareEnter.value && anyMod
          ? true
          : !submitWithBareEnter.value && !isPrimarySendMod && anyMod
            ? true // e.g. Shift/Option+Enter while in cmdEnter mode: keep as newline
            : false;

      if (shouldNewline) {
        // Insert a newline into the focused textarea (any-mod+Enter in enter mode).
        e.preventDefault();
        insertNewlineInFocusedTextarea();
        return;
      }
      if (shouldSubmit) {
        e.preventDefault();
        if (mixedSend.value && group!.finishReplyForSend()) return;
        if (onPage) {
          group!.sendKey();
          return;
        }
        // 纵向多题：发送快捷键智能推进（下一未答→看完提交→否则去下一未看），永不回跳已答。
        if (verticalMode.value) {
          onCmdEnter();
        } else if (isMulti.value && !onLastQuestion.value) {
          // 旧版顺序多题：非最后一题始终前往下一题（即使提交按钮已出现），最后一题才提交。
          goNext();
        } else {
          submit();
        }
        return;
      }
      // cmdEnter mode + bare Enter: let the browser insert a newline in the textarea.
    }
    if (mod && (e.key === "w" || e.key === "W")) {
      e.preventDefault();
      // 出现动画期内吞掉 ⌘W：防止用户为关闭其它窗口按下的 ⌘W 恰好误关刚弹出的弹窗（仍 preventDefault 拦住原生关窗）。
      if (Date.now() < appearGuardUntil) return;
      requestWindowClose();
      return;
    }
    // 语音输入快捷键（可在设置中自定义；空串=关闭）。
    if (
      (mixedSend.value || (canDictate.value && speech.speechSupported.value)) &&
      speech.speechShortcut.value &&
      matchShortcut(e, speech.speechShortcut.value)
    ) {
      e.preventDefault();
      if (mixedSend.value && e.repeat) return;
      // On a group page the card the user is in owns dictation.
      if (scope?.groupKind === "note" || mixedSend.value) group!.routeSpeech(toggleSpeechHere);
      else speech.toggleSpeech();
      return;
    }
    // 多题：CMD+] 下一题，CMD+[ 上一题（不影响 CMD+回车）。闪一下由 goNext/goPrev 内部统一处理（按钮/键盘一致）。
    if (isMulti.value && mod && e.key === "]") {
      e.preventDefault();
      goNext();
      return;
    }
    if (isMulti.value && mod && e.key === "[") {
      e.preventDefault();
      goPrev();
      return;
    }
    // CMD+数字（1-9）：选中/取消当前题对应序号的选项。
    if (!isNote.value && mod && e.key >= "1" && e.key <= "9") {
      const idx = Number(e.key) - 1;
      const opts = actionQuestion.value?.predefinedOptions;
      if (opts && idx < opts.length && idx < OPTION_HOTKEY_MAX) {
        e.preventDefault();
        toggleByIndex(idx);
        return;
      }
    }
    const tgt = e.target as HTMLElement | null;
    const typing =
      tgt && (tgt.tagName === "TEXTAREA" || tgt.tagName === "INPUT");
    if (!typing) attachmentKey(e);
  }

  // 方案6 预热：领用一次性守卫——首个带 request 的 init 才渲染，避免重复领用。
  let adopting = false;
  let interactionRendered = false;
  let appearance: { theme: ThemeMode; language?: string } | undefined;
  if (scope?.pin) watch(scope.pin, value => { if (value !== null) pinned.value = value; });

  // 把（含 request 的）init 渲染上屏：套主题/语言/来源 → 设 request → 报告 ready → 双 rAF 打点。
  // daemon 收到 ready 后统一决定前景显示或后方级联；冷/热 helper 都保持隐藏到该授权到达。
  function renderInit(init: PopupInit) {
    const interaction = init.interaction;
    if (disposed || !interaction || interactionRendered) return;
    interactionRendered = true;
    appearance = { theme: init.theme, language: init.language };
    if (popupActive.value) applyTheme(init.theme);
    // Exact language comes from popup_init; await chunk load only if it changed after prewarming.
    let localePending: Promise<unknown> | null = null;
    if (popupActive.value && typeof init.language === "string") {
      if (isLocaleReady("popup", init.language)) {
        applyLanguage(init.language);
      } else {
        localePending = ensureLocaleReady("popup", init.language);
      }
    }
    pinned.value = scope?.pin?.value ?? init.alwaysOnTop;
    if (scope?.pin && scope.pin.value === null) scope.pin.value = pinned.value;
    sourceName.value = init.sourceName;
    remoteOrigin.value = init.origin?.kind === "remote" ? init.origin : null;
    popupKind.value = init.kind ?? (interaction.type === "confirm" ? "permission" : "ask");
    remoteBodyState.value =
      init.origin?.kind === "remote" && (init.origin.bodyState === "loading" || init.origin.bodyState === "failed")
        ? init.origin.bodyState
        : "ready";
    remoteBodyError.value = null;
    projectName.value = init.projectName;
    projectPath.value = init.project;
    callerCwd.value = init.callerCwd ?? "";
    agentKind.value = init.agentKind ?? "";
    agentPid.value = init.agentPid ?? null;
    agentConsoleSessionId.value = init.agentConsoleSessionId ?? "";
    agentSessionId.value = init.agentSessionId?.trim() ?? "";
    const requestId = scope?.requestId ?? interaction.request.id;
    agentSessionTitle.value = earlySessionTitle?.requestId === requestId
      ? earlySessionTitle.title : init.agentSessionTitle ?? "";
    createdAtMs.value = init.createdAtMs ?? 0;
    // 领用/渲染即刻校准 now，避免 tick 首帧前相对时间偏大。
    nowMs.value = Date.now();
    // 语音设置改取自 popup_init（不再走 get_settings / 钥匙串）。
    speech.speechLang.value = init.speechLanguage || "auto";
    speech.speechShortcut.value = init.speechShortcut || "cmd+d";
    if (init.popupSubmitKey === "enter" || init.popupSubmitKey === "cmdEnter") {
      popupSubmitKey.value = init.popupSubmitKey;
    }
    verticalEnabled.value = init.verticalQuestions ?? true;
    const req = interaction.type === "ask" ? interaction.request : null;
    request.value = req;
    if (req?.async) scope?.updateNoteReplyMode?.(noteReplyMode.value);
    const liveQuestion = req?.whatsNext || req?.todoQueue ? req.questions[0] : null;
    liveStaticOptions = liveQuestion
      ? liveQuestion.predefinedOptions.filter((option) => !option.todoId)
      : [];
    confirmRequest.value = interaction.type === "confirm" ? interaction.request : null;
    permissionEdit.value = interaction.type === "confirm" ? init.popupEdit ?? null : null;
    permissionDiff.value = permissionEdit.value?.initialDiff
      ? {
          ...permissionEdit.value.initialDiff,
          requestId: interaction.type === "confirm" ? interaction.request.id : "",
        }
      : null;
    permissionDiffLoading.value = false;
    confirmChoiceIndex.value =
      interaction.type === "confirm" && interaction.request.presentation.defaultActionId
        ? interaction.request.choices.findIndex(
            (choice) => choice.id === interaction.request.presentation.defaultActionId
          )
        : null;
    if (confirmChoiceIndex.value === -1) confirmChoiceIndex.value = null;
    initialConfirmChoice.value = confirmChoiceIndex.value;
    // 档位选择器默认停在推荐档（D51）。
    confirmVariantLevel.value =
      interaction.type === "confirm"
        ? interaction.request.choices.find((choice) => choice.variant?.recommended)
            ?.variant?.level ?? 0
        : 0;
    confirmComment.value = "";
    showConfirmCloseWarning.value = false;
    const n = req?.questions.length ?? 0;
    resetComposerDock();
    chosenByQ.value = Array.from({ length: n }, () => []);
    inputByQ.value = Array.from({ length: n }, () => "");
    imagesByQ.value = Array.from({ length: n }, () => []);
    replyFilesByQ.value = Array.from({ length: n }, () => []);
    visited.value = Array.from({ length: n }, () => false);
    if (n > 0) visited.value[0] = true;
    // 重置每题 DOM 引用数组（v-for 重渲染会按索引回填）。
    inputRefs.value = [];
    cardRefs.value = [];
    sentinelRefs.value = [];
    thumbsRefs.value = [];
    focusedQ.value = null;
    current.value = 0;
    window.clearTimeout(claimDeadline);
    todoClaims.value = new Map();
    todos.value = [];
    todosLoaded.value = false;
    todosOpen.value = false;
    liveTodosExpanded.value = false;
    todoActions.resetTodoActions();
    quickReply.resetQuickReply();
    mention.resetTodoMention();
    annotations.resetAnnotations();
    attachmentAnnotations.reset();
    draftLoad.dismissDraftNotice();
    todoChosenIds.value = [];
    todoChosenSnapshots.value = {};
    attach.loadThumbs();
    // 纵向模式（实验开关开 且 多题）：不自动聚焦、保持全部折叠、建哨兵观察。
    // 否则（单题 / 旧版顺序模式）：聚焦当前题输入框 + 校正高度。
    const vertical = verticalEnabled.value && n > 1;
    const afterPaint = () => {
      // DOM 更新后再聚焦/建观察（此时 textarea / 哨兵已挂载）。
      nextTick(() => {
        if (!vertical && acceptsInput()) {
          if (!joinedDisplayedVisit) focusComposerIfInitiallyVisible(0);
          autoGrow(0);
        } else {
          setupQuestionObserver();
        }
      });
      // 双 rAF：第一帧让正文进入 DOM 并即将绘制，第二帧回调时该帧已真正合成上屏，
      // 此刻打点更贴近用户真正看到内容的时刻（比单 rAF 晚约 1 帧）。
      requestAnimationFrame(() => {
        requestAnimationFrame(() => {
          perfMarkFe("fe.painted");
          // The inbox sends scoped receipts after committing the layout and receiving core readiness.
          if (isConfirm.value && !scope) confirmPopupReady().catch(() => {});
          startPermissionDiffEnrichment();
          // harness 模式：内容已上屏即自动取消，免人工点按。
          if (init.perfAutodismiss && !isConfirm.value) {
            cancelPopup(scope?.requestId).catch(() => {});
          }
        });
      });
    };
    // Restore request-scoped state from an explicit Popup Host reload handoff before falling back
    // to abandoned-ask draft recovery.
    if (scope && (req || confirmRequest.value)) {
      const targetConfirmId = confirmRequest.value?.id ?? null;
      const stillMatches = () =>
        !disposed &&
        (req ? request.value?.id === req.id : confirmRequest.value?.id === targetConfirmId);
      void nextTick(async () => {
        let restoredFromReload = false;
        if (scope.reloaded?.value) {
          try {
            const handoff = await popupReloadDraftTake(requestId);
            if (handoff && stillMatches()) {
              restoredFromReload = true;
              if (handoff.kind === "ask" && req) {
                draftLoad.applyDraft(handoff, { silent: true });
                if (
                  typeof handoff.currentQuestion === "number" &&
                  handoff.currentQuestion >= 0 &&
                  handoff.currentQuestion < req.questions.length
                ) {
                  current.value = handoff.currentQuestion;
                  visited.value[handoff.currentQuestion] = true;
                }
                if (handoff.todoChosenIds?.length) {
                  todoChosenIds.value = [...handoff.todoChosenIds];
                }
                if (handoff.directive) {
                  armedDirective.value = {
                    kind: handoff.directive.kind,
                    scope: handoff.directive.scope,
                    note: handoff.directive.note ?? "",
                  };
                }
              } else if (handoff.kind === "confirm" && confirmRequest.value) {
                if (
                  handoff.choiceIndex !== null &&
                  handoff.choiceIndex >= 0 &&
                  handoff.choiceIndex < confirmRequest.value.choices.length
                ) {
                  confirmChoiceIndex.value = handoff.choiceIndex;
                }
                if (typeof handoff.variantLevel === "number") {
                  confirmVariantLevel.value = handoff.variantLevel;
                }
                if (handoff.comment) {
                  confirmComment.value = handoff.comment;
                }
              }
            }
          } catch {
            // Best-effort restore: continue normal card initialization on any IPC mismatch.
          }
        }
        if (!restoredFromReload && req) {
          await draftLoad.claimDraft(requestId, stillMatches);
        }
        if (req) discardReady.value = true;
      });
    }
    // Hidden windows have no display link, so readiness must not wait for rAF. nextTick is enough
    // to put this request into the DOM; wait for any deferred locale chunk first so the card never
    // appears in the wrong configured language after prewarming.
    const reportReady = () => {
      if (disposed) return;
      if (scope) scope.ready(scope.requestId);
      else popupShowWindow().catch(() => {});
      appearGuardUntil = Date.now() + APPEAR_GUARD_MS;
      afterPaint();
    };
    if (localePending) {
      void localePending.finally(() => {
        if (disposed) return;
        nextTick(reportReady);
      });
    } else {
      nextTick(reportReady);
    }
    // 内容已渲染：把其余初始化（事件监听 / 语音 / 自更新 / 终端探测）放到首帧之后，不阻塞首屏。
    void initAfterPaint(init);
  }

  // 预热弹窗领用：重新 pull popup_init，若已带 request 则渲染（一次性）。
  async function adopt() {
    if (request.value || confirmRequest.value || adopting) return;
    adopting = true;
    try {
      const init = await popupInit(scope?.requestId);
      if (init.interaction) {
        // 热路径领用：丢弃预热阶段缓存的标记（fe.bootstrap/fe.mounted/待命 popup_init 不属本次请求），
        // 只上报领用后的标记（如 fe.painted），避免污染时间线（负的 page boot）。
        if (init.perf) perfEnableFe(true);
        renderInit(init);
      }
    } catch (err) {
      console.error("popup adopt 失败", err);
    } finally {
      adopting = false;
    }
  }

  onMounted(async () => {
    // 同步窗口监听（开销极小）：放最前，保证粘贴 / 快捷键 / Esc 从首帧即可用。
    window.addEventListener("paste", onPaste);
    window.addEventListener("keydown", onKeydown);
    window.addEventListener("keyup", onKeyup);
    window.addEventListener("blur", onWindowBlur);
    document.addEventListener("mouseup", speech.onDocMouseUp);
    // Register pre-init listeners concurrently to avoid sequential IPC roundtrips before popupInit.
    const [offTitle, offShow] = await Promise.all([
      listen<{ requestId: string; title: string }>("popup-session-title", ({ payload }) => {
        const id = scope?.requestId ?? confirmRequest.value?.id ?? request.value?.id;
        if (disposed || (id && payload.requestId !== id) || !payload.title.trim()) return;
        earlySessionTitle = payload;
        if (interactionRendered) agentSessionTitle.value = payload.title;
      }),
      scope ? Promise.resolve(null) : listen("popup-show", () => { void adopt(); }),
    ]);
    unlistenSessionTitle = offTitle;
    unlistenShow = offShow;
    if (disposed) {
      unlistenSessionTitle?.();
      unlistenShow?.();
      return;
    }
    // 关键路径：第一步即取请求内容并渲染，尽快上屏；其余初始化全部移到渲染之后（见 initAfterPaint）。
    try {
      const init = await popupInit(scope?.requestId);
      if (disposed) return;
      // 后端在 helper 进程收到 ASKHUMAN_PERF_ID 时置 perf=true：开启前端埋点并冲刷此前缓存的标记。
      if (init.perf) perfEnableFe();
      perfMarkFe("fe.popup_init_done");
      if (init.interaction) {
        // 冷路径 / 已领用：直接渲染。
        renderInit(init);
      } else {
        // 预热待命：先按当前主题/语言渲染（窗口隐藏），等 popup-show 领用。
        applyTheme(init.theme);
        if (popupActive.value && typeof init.language === "string") applyLanguage(init.language);
        // 兜底竞态：领用可能发生在首个 popup_init 与监听注册之间，立即复查一次。
        void adopt();
      }
    } catch (err) {
      console.error("popup_init 失败", err);
      loadError.value = String(err);
      scope?.failed?.(String(err));
    }
  });

  // 首帧渲染后再执行的非关键初始化。这些监听对应的事件都由 daemon 在 show 之后才可能发来，
  // 或为用户 / 托盘触发，略晚于首帧注册无碍（自更新态另用 popupUpdateState() 拉初值兜底）。
  // 放此处是为了不阻塞弹窗首屏（原先这些 await 串在 popupInit 之前，正是「加载中」停留的来源）。
  async function initAfterPaint(init: PopupInit) {
    if (disposed) return;
    if (init.agentPid != null) {
      void applyAgentResolved(init.agentKind, init.agentPid, undefined);
    }
    let modePushed = false;

    if (isRemote.value) {
      void loadTodos();
      loadRemoteTodosProject();
    }
    // Register all post-paint listeners and secondary fetches concurrently instead of serially.
    // Register `todos-updated` before reading the initial list so no edit is missed in between.
    const [
      offTodosOrBody,
      offRemoteTodosUpdated,
      ,
      offNativePreview,
      offDrop,
      offSettings,
      ,
      ,
      offCloseReq,
      offFlash,
      offAgent,
      hint,
    ] = await Promise.all([
      !isRemote.value
        ? listen("todos-updated", () => { void loadTodos(); }).then((off) => {
            if (!disposed) void loadTodos();
            return off;
          })
        : listen<{ requestId: string; status: "loading" | "ready" | "failed"; error?: string | null }>(
            "popup-body-state",
            ({ payload }) => {
              const id = scope?.requestId ?? request.value?.id ?? confirmRequest.value?.id;
              if (disposed || !id || payload.requestId !== id) return;
              remoteBodyState.value = payload.status;
              remoteBodyError.value = payload.error ?? null;
            },
          ),
      isRemote.value
        ? listen("todos-updated", () => {
            if (!disposed && remoteTodosProject.value === null && remoteOrigin.value?.originRepo) {
              loadRemoteTodosProject();
            }
          })
        : Promise.resolve(null),
      Promise.all([attach.initAttachmentPreviewListeners(), sessionHistory.initPreviewListeners()]),
      listen<{ requestId: string; index: number; key: string; metaKey: boolean; shiftKey?: boolean; ctrlKey?: boolean; altKey?: boolean; selection?: string }>("popup-preview-native-key", event => {
        if (!acceptsInput()) return;
        const key = event.payload;
        const histActive =
          sessionHistory.previewOpen.value &&
          key.requestId === sessionHistory.previewOwnerId.value &&
          key.index === sessionHistory.previewPanelContext.previewIndex.value &&
          sessionHistory.previewPanelContext.panelContent.value?.kind === "native";
        const liveActive =
          key.requestId === request.value?.id &&
          key.index === attach.previewIndex.value &&
          attach.previewContent.value?.kind === "native";
        if ((!histActive && !liveActive) || showCancelConfirm.value || showConfirmCloseWarning.value) return;
        find.value.noteFindRegion("attachment");
        if (key.key === "interaction") return;
        if (key.key === "f" && key.metaKey && !key.altKey && !key.shiftKey) {
          find.value.openFind(true, "attachment", key.selection);
        } else {
          const keydown = new KeyboardEvent("keydown", { key: key.key, metaKey: key.metaKey, shiftKey: key.shiftKey, ctrlKey: key.ctrlKey, altKey: key.altKey, cancelable: true });
          if (scope?.group?.onPage.value) scope.group.routeNativeKey(keydown);
          else onKeydown(keydown);
        }
        // Native responders do not deliver the matching DOM keyup event.
        cmdHeld.value = false;
      }),
      routedByPage
        ? Promise.resolve(null)
        : (() => {
            let nestedOver: Element | null = null;
            const setNestedOver = (next: Element | null) => {
              if (nestedOver === next) return;
              if (nestedOver) dispatchNestedFileDrop(nestedOver, { type: "leave" });
              nestedOver = next;
              if (nestedOver) dispatchNestedFileDrop(nestedOver, { type: "over" });
            };
            return getCurrentWebview().onDragDropEvent((event) => {
            const payload = event.payload;
            const refused = !acceptsInput();
            const draggingOut = attach.draggingOut.value;
            if (payload.type === "enter" || payload.type === "over") {
              dragLog.seen(payload.type, payload.type === "enter" ? payload.paths : undefined,
                draggingOut ? { outcome: "own_drag_out" } : refused ? { outcome: "busy" } : {});
            } else if (payload.type === "leave") {
              setNestedOver(null);
              dragLog.left();
            }
            if (refused) {
              setNestedOver(null);
              if (payload.type === "drop") { dragLog.end(); ignoreDrop("busy", payload.paths); }
              return;
            }
            if (draggingOut) {
              setNestedOver(null);
              if (payload.type === "drop") {
                attach.draggingOut.value = false;
                dragLog.end();
                dragLog.send({ action: "drop", paths: payload.paths, outcome: "own_drag_out" });
              }
              dropTargetQ.value = null;
              return;
            }
            if (payload.type === "enter" || payload.type === "over" || payload.type === "drop") {
              const pos = payload.position;
              const points = dropPoints(pos ?? { x: 0, y: 0 }, {
                layout: scope?.layout?.value ?? null,
                scale: window.devicePixelRatio || 1,
                windows: isWindows,
              });
              let element: Element | null = null;
              for (const [px, py] of points) {
                element = document.elementFromPoint(px, py);
                if (element) break;
              }
              const nested = element?.closest("[data-todo-add-drop], [data-todo-thread-drop]") ?? null;
              if (nested) {
                dropTargetQ.value = null;
                if (payload.type === "drop") {
                  setNestedOver(null);
                  dragLog.end();
                  dispatchNestedFileDrop(nested, { type: "drop", paths: payload.paths });
                } else {
                  setNestedOver(nested);
                }
                return;
              }
              setNestedOver(null);
              if (payload.type !== "enter" && element?.closest(".attachment-preview, .attachment-preview-divider")) {
                dropTargetQ.value = null;
                if (payload.type === "drop") { dragLog.end(); ignoreDrop("on_preview", payload.paths, "preview"); }
                return;
              }
            }
            if (payload.type === "over") {
              const pos = payload.position;
              dropTargetQ.value = verticalMode.value
                ? questionAtPoint(pos?.x ?? 0, pos?.y ?? 0)
                : null;
              return;
            }
            const wasOver = dropTargetQ.value;
            dropTargetQ.value = null;
            if (payload.type !== "drop") return;
            dragLog.end();
            const pos = payload.position;
            const qIndex = wasOver ?? questionAtPoint(pos?.x ?? 0, pos?.y ?? 0);
            dropInto(payload.paths, qIndex, verticalMode.value ? "card" : "body")
              .catch(() => dragLog.send({ action: "error" }));
          });
          })(),
      listen<{
        theme?: ThemeMode;
        language?: string;
        speechLanguage?: string;
        speechShortcut?: string;
        popupSubmitKey?: "cmdEnter" | "enter";
      }>("settings-updated", (e) => {
        if (appearance) {
          if (typeof e.payload.theme === "string") appearance.theme = e.payload.theme;
          if (typeof e.payload.language === "string") appearance.language = e.payload.language;
        }
        if (popupActive.value && typeof e.payload.theme === "string") {
          applyTheme(e.payload.theme);
        }
        if (typeof e.payload.language === "string") {
          if (popupActive.value) applyLanguage(e.payload.language);
          else preloadLocale("popup", e.payload.language);
        }
        if (typeof e.payload.speechLanguage === "string")
          speech.speechLang.value = e.payload.speechLanguage || "auto";
        if (typeof e.payload.speechShortcut === "string")
          speech.speechShortcut.value = e.payload.speechShortcut;
        if (
          e.payload.popupSubmitKey === "enter" ||
          e.payload.popupSubmitKey === "cmdEnter"
        ) {
          popupSubmitKey.value = e.payload.popupSubmitKey;
        }
      }),
      speech.initSpeech(),
      update.initUpdateState(),
      scope
        ? Promise.resolve(null)
        : listen("popup-close-requested", () => {
            if (isConfirm.value) requestConfirmClose();
            else requestCancel();
          }),
      listen("popup-flash", () => {
        if (popupActive.value) triggerFlash();
      }),
      listen<PushedAgent & { requestId?: string }>(
        "agent-resolved",
        (e) => {
          if (scope && e.payload.requestId !== scope.requestId) return;
          if (e.payload.replyMode !== undefined) {
            modePushed = true;
            updateNoteReplyMode(e.payload.replyMode);
          }
          void applyAgentResolved(
            e.payload.kind,
            e.payload.pid,
            e.payload.launchId
          );
        },
      ),
      popupSetupHint().catch(() => null),
    ]);
    if (!isRemote.value) {
      unlistenTodos = offTodosOrBody;
    } else {
      unlistenBodyState = offTodosOrBody;
      unlistenTodos = offRemoteTodosUpdated;
    }
    unlistenNativePreview = offNativePreview;
    unlistenDrop = offDrop;
    unlistenSettings = offSettings;
    unlistenCloseReq = offCloseReq;
    unlistenFlash = offFlash;
    unlistenAgent = offAgent;
    if (disposed) {
      unlistenTodos?.();
      unlistenBodyState?.();
      unlistenNativePreview?.();
      unlistenDrop?.();
      unlistenSettings?.();
      unlistenCloseReq?.();
      unlistenFlash?.();
      unlistenAgent?.();
      return;
    }
    if (hint !== null) setupHint.value = hint;
    // Pull initial agent info after agent-resolved listener is active so a pushed mode is never overwritten.
    try {
      const r = await popupAgentResolved(scope?.requestId);
      if (!modePushed && r.replyMode !== undefined) updateNoteReplyMode(r.replyMode);
      if (r.kind || r.pid != null || r.launchId) {
        void applyAgentResolved(r.kind, r.pid, r.launchId);
      }
    } catch {
      /* Ignore when no daemon is running. */
    }
  }

  /// 应用 daemon 异步解析出的 agent 信息：补全家族 badge 文案，并据 pid 解析所在终端把 badge 升级成
  /// 「可点 + ↗」。幂等：pull 初值与事件可能各触发一次，重复设值无副作用。
  async function applyAgentResolved(
    kind: string | null | undefined,
    pid: number | null | undefined,
    launchId: string | null | undefined
  ) {
    if (kind && !agentKind.value) agentKind.value = kind;
    if (launchId) {
      agentLaunchId.value = launchId;
      if (isWindows) agentTerminal.value = "windows-terminal";
    }
    if (pid != null) {
      agentPid.value = pid;
      if (launchId && isWindows) return;
      try {
        agentTerminal.value = (await popupAgentTerminal(pid)) ?? null;
      } catch {
        /* 探测失败：保持纯文字 badge */
      }
    }
  }

  onBeforeUnmount(() => {
    window.clearTimeout(claimDeadline);
    disposed = true;
    scope?.restoreFocus?.(null);
    scope?.draftReader?.(null);
    scope?.reloadReader?.(null);
    scope?.dropReceiver?.(null);
    window.removeEventListener("paste", onPaste);
    window.removeEventListener("keydown", onKeydown);
    window.removeEventListener("keyup", onKeyup);
    window.removeEventListener("blur", onWindowBlur);
    document.removeEventListener("mouseup", speech.onDocMouseUp);
    scope?.group?.register(null);
    sessionHistory.dispose();
    attach.disposeAttachments();
    unlistenDrop?.();
    unlistenSettings?.();
    update.disposeUpdateState();
    unlistenCloseReq?.();
    unlistenFlash?.();
    unlistenAgent?.();
    unlistenSessionTitle?.();
    unlistenTodos?.();
    unlistenShow?.();
    unlistenNativePreview?.();
    unlistenBodyState?.();
    sharedClock.release();
    if (flashTimer) window.clearTimeout(flashTimer);
    if (copiedTimer) window.clearTimeout(copiedTimer);
    if (dropNoticeTimer) clearTimeout(dropNoticeTimer);
    io?.disconnect();
    io = null;
    composerResizeObserver?.disconnect();
    composerResizeObserver = null;
    scrollSpyPending = false;
    if (scrollRaf) cancelAnimationFrame(scrollRaf);
    speech.disposeSpeech();
  });

  const hasDraft = computed(() => hasAnyContent.value || hasTodoDraft.value || !!quickReply.quickReplyDirective.value
    || !!confirmComment.value.trim() || (isConfirm.value && confirmChoiceIndex.value !== initialConfirmChoice.value));
  if (scope) watch(hasDraft, value => scope.draft(scope.requestId, value), { immediate: true });
  if (scope?.completion) watch(scope.completion, value => {
    if (value) { submissionError.value = null; submitting.value = true; speech.stopListening(); }
  });
  scope?.restoreFocus?.(() => {
    if (!disposed && acceptsInput() && !verticalMode.value && !isConfirm.value) {
      focusComposerIfInitiallyVisible(current.value);
    }
  });
  scope?.draftReader?.(collectDraft);
  scope?.reloadReader?.(collectReloadState);
  // A note group page reaches this core through this port for modal keys, paste, and the attachment panel.
  const groupPort = {
    modalKeydown: (e: KeyboardEvent) => annotations.handleAnnotationKeydown(e),
    paste: pasteImages,
    nativeKeydown: (event: KeyboardEvent) => {
      if (!onKeydown(event)) return false;
      cmdHeld.value = false;
      return true;
    },
    attachmentKey: (e: KeyboardEvent) => {
      // The keys are this card's when the focus is in it or in the panel it opened; Esc closes the one panel that is open.
      const target = e.target instanceof Text ? e.target.parentElement : e.target instanceof Element ? e.target : document.activeElement;
      const own = noteMemberOf(target) === scope!.requestId
        || (combinedPreviewOpen.value && !!target?.closest(".attachment-preview"));
      if (!own && !(e.key === "Escape" && combinedPreviewOpen.value)) return false;
      return handleAnyAttachmentKey(e);
    },
    state: {
      discardSummary,
      discardReady,
      hasContent: hasAnyContent,
      submitting,
      picturesPending,
      notes: computed(() => annotations.annotationNotes.value.map(({ id, quote, note, anchored }) => ({ id, quote, note, anchored }))),
      heading: computed(() => ({
        time: noteCardTime(createdAtMs.value),
        excerpt: noteExcerpt(!isNote.value && annotationTarget.value === "question" ? questions.value[0].message : messageText.value),
      })),
      listening: speech.listening,
      modal: annotationModalOpen,
    },
    ownsDockElement: (element: EventTarget | null) => dockedComposerQ.value !== null && element instanceof Node && composerLanded(element),
    locateNote: annotations.locateAnnotation,
    editNote: annotations.editAnnotation,
    removeNote: annotations.removeAnnotation,
    toggleSpeech: toggleSpeechHere,
    stopSpeech: speech.stopListening,
  };
  function replyActivity(element: Element | null) {
    if (!element || inputRefs.value[0] !== element) return null;
    return composingQ === 0 || inputByQ.value[0].trim() || ownerManuallyActivated.value ? "editing" : "idle";
  }
  if (scope?.groupKind === "note") scope.group!.register({
    ...groupPort,
    kind: "note",
    state: { ...groupPort.state, replyFilled: noteReplyFilled, action: noteAction,
      focusedReplyActivity: computed(() => focusedQ.value === 0 ? replyActivity(document.activeElement) : null),
      typed: computed(() => (inputByQ.value[0] ?? "").trim().length > 0) },
    focusReply: focusNoteReply,
    replyActivity,
    clearReply: clearNoteReply,
    submit: wake => submitWith(undefined, wake),
    submitNote: () => submitWith(undefined, false, { kind: "note" }),
  });
  else if (scope?.groupKind === "ask") scope.group!.register({
    ...groupPort,
    kind: "ask",
    answersIntent,
    submitAnswer: intent => submitWith(intent.kind === "preset" ? intent.text : undefined, undefined, { kind: "ask", intent }),
    focusDefaultIfVisible: () => {
      if (!verticalEnabled.value || questions.value.length <= 1) focusComposerIfInitiallyVisible(current.value);
    },
  });
  // The page's drop controller hands over files through this, whether or not this request is the one on screen.
  scope?.dropReceiver?.({
    currentQuestion: () => current.value,
    draggingOut: () => attach.draggingOut.value,
    endDragOut: () => { attach.draggingOut.value = false; },
    acceptDrop: async (paths, question) => {
      const result = await addDroppedPaths(paths, question);
      // Dropping on a card is working on that question, like clicking it.
      if (addedCount(result) && verticalMode.value) setActive(question, false);
      return result;
    },
  });
  watch(popupActive, active => {
    if (!active) { cmdHeld.value = false; speech.stopListening(); }
    else {
      if (appearance) { applyTheme(appearance.theme); if (appearance.language) applyLanguage(appearance.language); }
      nextTick(() => {
        if (disposed) return;
        scheduleScrollWork();
        if (!noteFind) find.value.refreshFind();
      });
    }
  });

  return {
    popupActive,
    pageCancelCovered,
    pageCancelError: computed(() => scope?.pageCancelError?.value),
    submissionError: computed(() => scope?.batchError?.value
      ?? (submissionError.value === noteUnavailable || noteAction.value === "unavailable" ? t("popup.note.unavailable") : submissionError.value)),
    hasDraft,
    // Native preview uses the same submit policy and temporarily yields to root overlays.
    submitWithBareEnter,
    nativePreviewBlocked,
    registerNativePreviewSync: scope?.nativePreviewSync,
    dispatchNativePreview: scope?.dispatchNativePreview,
    // In-page find
    find,
    registerAttachmentFind,
    noteFindInteraction,
    refreshFind: () => find.value.refreshFind(),
    // 请求 / 加载态
    request,
    confirmRequest,
    isConfirm,
    isNote,
    isAwayReport,
    noteReplyDisabled,
    loadError,
    // 视图 / 复制
    viewSource,
    copiedMessage,
    copyMessage,
    onContentClick,
    // 题目与作答
    questions,
    total,
    isAnswered,
    isMulti,
    verticalMode,
    selectOnly,
    single,
    current,
    actionQuestionIndex,
    currentQuestion,
    chosenByQ,
    inputByQ,
    imagesByQ,
    replyFilesByQ,
    userInput,
    images,
    replyFiles,
    transitionName,
    allViewed,
    expandedQ,
    optionHotkey,
    cardOptionHotkey,
    toggle,
    pickFiles,
    removeImage,
    removeReplyFile,
    autoGrow,
    onTextareaFocus,
    onTextareaBlur,
    onComposerInput,
    onComposerKeyup,
    onComposerClick,
    onComposerMouseDown,
    activateComposer,
    onComposerCompositionStart,
    onComposerCompositionEnd,
    focusQuestionAction,
    skipToQuestion,
    // DOM refs
    setInputRef,
    setComposerAnchorRef,
    setComposerHomeRef,
    setComposerDockRef,
    composerDockTargetId,
    composerAnchorStyle,
    setCardRef,
    sequentialAnswerRef,
    setSentinelRef,
    setThumbsRef,
    fileRef,
    contentRef,
    // Note group page: this card's place in it (see `scope.group`), and what its head, reply slot and footer read
    pageLink: scope?.group,
    createdAtMs,
    hasAnyContent,
    attachmentAnnotations,
    noteReplyFilled,
    clearNoteReply,
    clearUnavailableReply,
    focusNoteReply,
    suppressInitialComposerFocus,
    onGroupPage,
    noteOnGroupPage,
    findPrefix,
    qHeaderRef,
    onFileChange,
    composerOwnerQ,
    dockedComposerQ,
    returnComposerHome,
    // Message / 头部
    isRemote,
    remoteHostId,
    remoteHostName,
    remoteHostIcon,
    remoteInlineAssets,
    remoteTodoRefs,
    remoteAgentRefs,
    remoteTodosProject,
    remoteBodyState,
    remoteBodyError,
    remoteBodyReady,
    remoteActionWarning,
    retryRemoteBody,
    dismissingRemote,
    dismissRemoteLocally,
    messageText,
    showDescription,
    questionAsMessage,
    showQuestionHeader,
    questionHeaderLabel,
    headerPrefix,
    headerSuffix,
    agentKind,
    agentLabel,
    sourceName,
    agentFocusable,
    agentInline,
    onFocusAgentTerminal,
    projectName,
    projectPath,
    callerCwd,
    onOpenWorkspace,
    popupTimeRel,
    popupTimeAbs,
    attachments,
    // 导航 / 提交
    scrolled,
    cmdHeld,
    flashing,
    onScroll,
    syncContentScrollTop,
    onContentWheel,
    onDrop,
    dropTargetQ: aimedQuestion,
    dropCardLabel,
    dropHint,
    dropNotice,
    setActive,
    goToQuestion,
    goPrev,
    goNext,
    onQuestionEntered,
    canGoPrev,
    onLastQuestion,
    submitShowsCmdEnter,
    submitKeyLabel,
    submitPrimary,
    nextPrimary,
    lastSeen,
    canSubmit,
    mixedSend,
    canCancelMixedPage,
    canSendMixedPage,
    mixedPageSending,
    mixedSendKey,
    picturesPending,
    submitting,
    submit,
    noteAction,
    showWakeConfirm,
    dismissWakeConfirm,
    confirmWake,
    requestCancel,
    doCancel,
    showCancelConfirm,
    dismissCancelConfirm,
    // ⌘/Ctrl+W 只在独立窗口里等于「取消」按钮；合并窗口里它关闭整个窗口，故按钮上不标注它。
    cancelKeyHint: !scope,
    // 确认弹窗（agent 权限确认）
    confirmChoiceIndex,
    confirmComment,
    confirmInput,
    showConfirmInput,
    confirmCanSubmit,
    confirmDetailHtml,
    confirmToolName,
    confirmRows,
    confirmVariantLevel,
    confirmVariantLevels,
    confirmVariantRecommendedLevel,
    selectConfirmVariantLevel,
    permissionEdit,
    permissionDiff,
    permissionDiffLoading,
    selectConfirmChoice,
    submitConfirm,
    requestConfirmClose,
    showConfirmCloseWarning,
    dismissConfirmCloseWarning,
    confirmCloseAndDeny,
    // 稍后回答 / 缩回小窗（仅合并窗口提供；独立单请求窗口没有这些入口）
    laterAvailable: computed(() => !!scope?.markLater),
    laterMarked: computed(() => !!scope?.secondary?.value),
    toggleLater: () => { if (scope?.secondary?.value) scope.unmarkLater?.(); else scope?.markLater?.(); },
    shrinkAvailable: computed(() => !!scope?.shrinkWindow),
    shrinkWindow: () => scope?.shrinkWindow?.(),
    // 顶栏动作
    pinned,
    togglePin,
    popupRequestId: computed(() => scope?.requestId ?? confirmRequest.value?.id ?? request.value?.id ?? ""),
    agentSessionId,
    agentSessionTitle,
    agentConsoleAvailable,
    openAgentConsoleWindow,
    openSettingsWindow,
    openTodosWindow,
    todosShortcutAvailable,
    onTodosShortcut,
    openHistoryWindow,
    // Quick-reply menu, the directive armed from it, and the escalation banner
    armedDirective,
    ...quickReply,
    // The todos an `@` offers in the reply field
    ...mention,
    // Notes on passages of the Agent's text (the selection button, editor, footer chip and list)
    ...annotations,
    // The line that says this card came up with an abandoned ask's unsent content (spec popup-draft-on-cancel D7)
    draftNotice: draftLoad.draftNotice,
    dismissDraftNotice: draftLoad.dismissDraftNotice,
    // 设置向导提示条
    setupHint,
    setupHintAct,
    setupHintDismiss,
    // 待办下拉区（spec todo-whats-next D7）
    todos,
    todoChoices,
    todoClaims,
    todoDiscussions,
    todosOpen,
    todoChosenIds,
    todoChipsEnabled,
    todoSectionVisible,
    toggleTodo,
    // The todo lists of the page and their actions (docs/specs/todo-list-actions.md): the options of What's next and
    // of a Stop confirmation are the live queue, the section is the ordinary question's.
    liveTodoOptions,
    liveTodosCanFold,
    liveTodosExpanded,
    liveTodosCount,
    toggleLiveTodosExpanded,
    liveTodoLayout,
    hasTodoList,
    completingTodoIds: todoActions.completingTodoIds,
    confirmDeleteTodoId: todoActions.confirmDeleteTodoId,
    addedTodoId: todoActions.addedTodoId,
    isTodoCompleting: todoActions.isTodoCompleting,
    completeTodo: todoActions.completeTodo,
    undoCompleteTodo: todoActions.undoCompleteTodo,
    askDeleteTodo: todoActions.askDeleteTodo,
    removeTodo: todoActions.removeTodo,
    todoAddOpen: todoActions.todoAddOpen,
    todoDraft: todoActions.todoDraft,
    todoAdding: todoActions.todoAdding,
    todoAddError: todoActions.todoAddError,
    todoAddInputEl: todoActions.todoAddInputEl,
    todoAttachments: todoActions.todoAttachments,
    todoAddCanAttach: todoActions.todoAddCanAttach,
    openTodoAdd: todoActions.openTodoAdd,
    closeTodoAdd: todoActions.closeTodoAdd,
    submitTodoAdd: todoActions.submitTodoAdd,
    // 子域
    ...speech,
    // On a note group page one card dictates at a time, so the mic button and the hotkey go through this.
    toggleSpeech: toggleSpeechHere,
    ...attach,
    previewOpen: combinedPreviewOpen,
    previewLayout: combinedPreviewLayout,
    previewTransition: combinedPreviewTransition,
    stopPreview: stopAnyPreview,
    resizePreview: resizeAnyPreview,
    handleAttachmentKey: handleAnyAttachmentKey,
    sessionHistory,
    ...update,
  };
}
