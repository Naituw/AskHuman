<script setup lang="ts">
import { useI18n } from "vue-i18n";
import { computed, onBeforeUnmount, ref, watch } from "vue";
import { type PopupContext, type PopupMemberEntry } from "./context";
import type { HtmlFindKey } from "../../lib/htmlFind";
import { noteMemberOf, type NoteMemberAttrs } from "./pageMemberLink";
import type { NoteVisitFind } from "./noteVisitFind";
import { useNoteVisitLayout } from "./useNoteVisitLayout";
import { newComposerDockTargetId } from "./composerDock";
import { frozenMainStyle } from "./usePreviewDivider";
import { previewSide } from "./inboxPreviewLayout";
import MemberProvider from "./MemberProvider.vue";
import PopupFrame from "./PopupFrame.vue";
import PopupNavbar from "./PopupNavbar.vue";
import DevVerificationBanner from "./DevVerificationBanner.vue";
import FindBar from "./FindBar.vue";
import ConfirmPane from "./ConfirmPane.vue";
import MessageSection from "./MessageSection.vue";
import { useWorkspace } from "./inboxWorkspace";
import QuestionCards from "./QuestionCards.vue";
import QuestionSkipLink from "./QuestionSkipLink.vue";
import SequentialPane from "./SequentialPane.vue";
import TodoSection from "./TodoSection.vue";
import ComposerDock from "./ComposerDock.vue";
import ArmedDirectiveBar from "./ArmedDirectiveBar.vue";
import EscalatedNotice from "./EscalatedNotice.vue";
import DraftNotice from "./DraftNotice.vue";
import PopupFooter from "./PopupFooter.vue";
import PopupOverlays from "./PopupOverlays.vue";
import PopupMemberPreview from "./PopupMemberPreview.vue";
import AnnotationLayer from "./AnnotationLayer.vue";
import NoteBody from "./NoteBody.vue";
import NoteDropFrame from "./NoteDropFrame.vue";
import PageCardHead from "./PageCardHead.vue";
import SessionHistoryPullHeader from "./SessionHistoryPullHeader.vue";
import SessionHistoryThread from "./SessionHistoryThread.vue";
import { useSessionHistoryPull } from "./useSessionHistoryPull";
import "./popup.css";

const props = defineProps<{
  members: readonly PopupMemberEntry[]; representativeId: string; updating?: boolean; visitFind?: NoteVisitFind;
  questionId?: string | null;
  questionIsMulti?: boolean;
  // Undefined uses the standalone core, null means an inbox visit has no owner, and a string names the owner.
  previewOwnerId?: string | null;
  holdPreview?: boolean;
  answerShown?: boolean;
}>();
const { t } = useI18n();

const representative = computed(() => props.members.find(member => member.id === props.representativeId)!);
const page = computed(() => representative.value.contexts.ctx);
const readyMembers = computed(() => props.members.filter(({ contexts: { ctx } }) => ctx.request.value || ctx.confirmRequest.value));
const readyRepresentative = computed(() => readyMembers.value.find(member => member.id === props.representativeId));
const actionRepresentative = computed(() => props.questionId
  ? readyMembers.value.find(member => member.id === props.questionId)
  : readyRepresentative.value);
const face = computed<PopupMemberEntry | undefined>(previous => actionRepresentative.value ?? (props.questionId
  ? readyMembers.value.find(member => member.id === previous?.id) ?? readyMembers.value[0]
  : undefined));
const facePage = computed(() => face.value?.contexts.ctx ?? page.value);
const waitingForQuestion = computed(() => !!props.questionId && !actionRepresentative.value);
const questionError = computed(() => props.members.find(member => member.id === props.questionId)?.contexts.ctx.loadError.value);
const hasDisplayedCard = computed(() => readyMembers.value.length > 0);

const contentEl = ref<HTMLElement | null>(null);
const sessionHistoryRef = ref<InstanceType<typeof SessionHistoryThread> | null>(null);
const historyFarAbove = ref(false);
const canPullSessionHistory = computed(() =>
  Boolean(face.value && !facePage.value.isConfirm.value && !facePage.value.request.value?.setupProbe),
);
const historyPull = useSessionHistoryPull({
  contentEl,
  requestId: computed(() => face.value?.id ?? ""),
  canOpen: canPullSessionHistory,
  isOpen: computed(() => !!facePage.value.sessionHistory.open.value),
  canLoadOlder: computed(
    () =>
      canPullSessionHistory.value &&
      !!facePage.value.sessionHistory.more.value &&
      !facePage.value.sessionHistory.loading.value &&
      !facePage.value.sessionHistory.loadingOlder.value,
  ),
  onOpen: () => {
    if (!facePage.value.sessionHistory.open.value) {
      void facePage.value.sessionHistory.toggle();
    }
  },
  onLoadOlder: () => {
    void sessionHistoryRef.value?.loadOlder();
  },
});
function setContentRef(el: HTMLElement | null) {
  const previous = contentEl.value;
  contentEl.value = el;
  if (props.visitFind && (el !== null || props.visitFind.contentRef.value === previous)) props.visitFind.contentRef.value = el;
}
const renderedCores = computed(() => readyMembers.value.map(member => member.contexts.ctx));
const bodyDropHint = computed(() => props.questionId
  ? actionRepresentative.value?.contexts.ctx.dropHint.value
  : renderedCores.value.find(ctx => ctx.dropHint.value)?.dropHint.value);
function releaseContent(ctx: (typeof renderedCores.value)[number], el: HTMLElement | null) {
  if (ctx.contentRef.value === el) ctx.contentRef.value = null;
}
// Bind the shared scroller after the frame patches and before the cores' nextTick readiness callbacks.
watch([renderedCores, contentEl], ([cores, el], [previous, previousEl]) => {
  for (const ctx of previous) {
    if (!cores.includes(ctx)) releaseContent(ctx, previousEl);
  }
  for (const ctx of cores) ctx.contentRef.value = el;
}, { flush: "post" });
onBeforeUnmount(() => {
  for (const ctx of renderedCores.value) releaseContent(ctx, contentEl.value);
});

const fileInputs = new Map<PopupContext, HTMLInputElement>();
function setFileRef(ctx: PopupContext, input: HTMLInputElement | null) {
  if (input) {
    fileInputs.set(ctx, input);
    ctx.fileRef.value = input;
  } else {
    if (ctx.fileRef.value === fileInputs.get(ctx)) ctx.fileRef.value = null;
    fileInputs.delete(ctx);
  }
}

function onMarkdownContentUpdated(event: Event) {
  const memberId = noteMemberOf(event.target);
  if (memberId !== null) {
    readyMembers.value.find(member => member.id === memberId)!.contexts.ctx.reapplyAnnotations();
  } else if (renderedCores.value.length === 1) {
    renderedCores.value[0].reapplyAnnotations();
  } else if ((event.target as HTMLElement).hasAttribute("data-annotation-root")) {
    // Hidden group cards have no member marker, but can still finish rendering Markdown.
    renderedCores.value.find(ctx => ctx.annotationRoot() === event.target)!.reapplyAnnotations();
  }
  page.value.refreshFind();
}

// A find shortcut typed inside an HTML preview in the message never reaches the window's key handler: the preview
// forwards it, and it is acted on as long as the window takes keys at all.
function onFindFrameKey(event: Event) {
  if (facePage.value.nativePreviewBlocked.value) return;
  const { key, selection } = (event as CustomEvent<{ key: HtmlFindKey; selection: string }>).detail;
  find.value.handleFrameKey(key, selection);
}

const workspace = useWorkspace();
// A mixed visit adopts its flat layout with the second visible card.
const flatNotes = computed(() => facePage.value.onGroupPage.value && (!props.questionId || readyMembers.value.length > 1));
// The visit owns the target even when a different member becomes its first card.
const visitDockTargetId = newComposerDockTargetId();
const noteDockTargetId = computed(() => props.visitFind ? visitDockTargetId : undefined);
const dockOwner = computed(() => renderedCores.value.find(ctx => ctx.dockedComposerQ.value !== null) ?? page.value);
const development = computed(() => facePage.value.request.value?.message.development);

const visitLayout = computed(() => ({
  ids: readyMembers.value.map(member => member.id),
  questionId: props.questionId,
  flat: flatNotes.value,
  shown: !!props.visitFind && props.answerShown === true,
}));
const syncScroll = (top: number) => {
  for (const ctx of renderedCores.value) ctx.syncContentScrollTop(top);
};
const { replyIsEntering, questionIsEntering, consumeLayoutScroll, clearScrollMark, onContentKeydown, finishEntry } = useNoteVisitLayout(
  contentEl, visitLayout, ids => {
    for (const id of ids) readyMembers.value.find(member => member.id === id)!.contexts.ctx.suppressInitialComposerFocus();
  }, syncScroll,
);
const regions = computed(() => readyMembers.value.map(member => {
  const ctx = member.contexts.ctx;
  const memberAttrs: (NoteMemberAttrs & { class?: string }) | undefined = !ctx.isNote.value && ctx.onGroupPage.value
    ? { "data-note-member": member.id, class: questionIsEntering(member.id) ? "ng-question-enter" : undefined } : undefined;
  return { ...member, ctx, memberAttrs };
}));
watch(facePage, ctx => {
  if (props.visitFind && contentEl.value) ctx.syncContentScrollTop(contentEl.value.scrollTop);
}, { flush: "post" });
// The note card a file drag is aimed at, if any. A question card wears its own frame; a note card is a run of elements.
const aimedNote = computed(() => regions.value.find(member => member.ctx.isNote.value && member.ctx.dropCardLabel.value !== undefined));

function onScroll(event: Event) {
  const top = contentEl.value!.scrollTop;
  if (consumeLayoutScroll(top)) syncScroll(top);
  else facePage.value.onScroll(event);
}
function onContentWheel(event: WheelEvent) {
  clearScrollMark();
  facePage.value.onContentWheel(event);
}

const previewOwner = computed(() => props.previewOwnerId == null
  ? face.value!
  : readyMembers.value.find(member => member.id === props.previewOwnerId)!);
const historyPreviewActive = computed(() => !!facePage.value.sessionHistory.previewOpen.value);
const previewPanelOverride = computed(() =>
  historyPreviewActive.value ? facePage.value.sessionHistory.previewPanelContext : undefined,
);
const previewProviderKey = computed(() => `${previewOwner.value.id}:${historyPreviewActive.value ? "history" : "live"}`);
const shownPreview = computed(() => {
  if (props.previewOwnerId === undefined) return page.value.previewLayout.value;
  const allocation = representative.value.scope!.layout!.value;
  // While switching messages in the persistent window, hold the incoming visit's preview until
  // native has decided whether it fits beside the window or would open in-window (D150).
  if (props.holdPreview) {
    return {
      side: "closed",
      mainWidth: allocation?.mainWidth ?? facePage.value.previewLayout.value.mainWidth,
      revision: allocation?.revision ?? 0,
      previewWidth: undefined,
    } as const;
  }
  // The side follows the window native has laid out, never the request to open or close the preview (the owner id is
  // that request). Until native has prepared the new window the old one is still on screen and the page is pinned to
  // it; closing the side ahead of that lets the main column spread over the wide window and clamps the reader's place.
  return {
    side: previewSide(allocation),
    mainWidth: allocation?.mainWidth ?? facePage.value.previewLayout.value.mainWidth,
    revision: allocation?.revision ?? 0,
    previewWidth: allocation?.overlay ? allocation.previewWidth : undefined,
  } as const;
});
const shellStyle = computed(() => {
  const allocation = representative.value.scope?.layout?.value;
  const fixed = !!allocation?.canvas && allocation.canvas.frozen !== false;
  // A drawer is no column of the shell: the answer keeps all of it and the preview floats over its right edge.
  const split = shownPreview.value.side !== "closed" && shownPreview.value.side !== "overlay";
  return { gridTemplateColumns: split
    ? `${allocation?.mainWidth ?? shownPreview.value.mainWidth}px 6px ${fixed ? `${allocation!.previewWidth}px` : "minmax(0, 1fr)"}`
    : fixed ? `${allocation!.mainWidth}px` : "minmax(0, 1fr)",
    gridTemplateRows: "minmax(0, 1fr)", gridTemplateAreas: split ? "'main divider preview'" : "'main'" };
});
const mainTransitionStyle = computed(() => frozenMainStyle(facePage.value.previewTransition.value));
const find = computed(() => props.visitFind ? props.visitFind.session : facePage.value.find.value);
</script>

<template>
  <div v-if="!hasDisplayedCard" class="popup popup-status" data-tauri-drag-region>
    <p v-if="page.loadError.value" class="status-error">
      {{ t("popup.loadError", { msg: page.loadError.value }) }}
    </p>
    <p v-else class="status-loading">{{ t("popup.loading") }}</p>
  </div>

  <PopupFrame
    v-else
    :shell-style="shellStyle"
    :data-preview-side="shownPreview.side"
    :flat-notes="flatNotes"
    :main-transition-style="mainTransitionStyle"
    :cmd-held="facePage.cmdHeld.value"
    :note-find-interaction="facePage.noteFindInteraction"
    :on-drop="facePage.onDrop"
    :on-background-click="facePage.onBackgroundClick"
    :set-content-ref="setContentRef"
    :on-scroll="onScroll"
    :on-content-wheel="onContentWheel"
    :clear-layout-scroll="clearScrollMark"
    :on-content-keydown="onContentKeydown"
    :on-content-animation="finishEntry"
    :on-markdown-content-updated="onMarkdownContentUpdated"
    :on-find-frame-key="onFindFrameKey"
  >
    <template #flash-overlay>
      <MemberProvider v-if="face" :key="face.id" :contexts="face.contexts">
        <div v-if="facePage.flashing.value" class="flash-overlay" aria-hidden="true"></div>
      </MemberProvider>
    </template>
    <template #drop-hint>
      <MemberProvider v-if="face" :key="face.id" :contexts="face.contexts">
        <!-- Files over the answer area (inbox): a dashed frame and a pill that says where they will go. -->
        <Transition name="drop-hint">
          <div v-if="bodyDropHint" class="drop-hint" aria-hidden="true"><span>{{ bodyDropHint }}</span></div>
        </Transition>
      </MemberProvider>
      <!-- Files over a note card: the same frame and pill, around the whole card. -->
      <NoteDropFrame v-if="aimedNote && contentEl" :key="aimedNote.id" :content="contentEl" :member="aimedNote.id" :label="aimedNote.ctx.dropCardLabel.value!" />
    </template>
    <template #navbar>
      <MemberProvider v-if="face" :key="face.id" :contexts="face.contexts">
        <PopupNavbar :grouped="facePage.isNote.value ? flatNotes : facePage.onGroupPage.value" />
      </MemberProvider>
    </template>
    <template #notices>
      <MemberProvider v-if="face" :key="face.id" :contexts="face.contexts">
        <div
          v-if="facePage.remoteActionWarning.value"
          class="remote-action-banner"
          data-testid="remote-action-banner"
          role="note"
        >
          <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
            <rect x="2" y="4" width="20" height="14" rx="2" />
            <path d="M8 20h8" />
          </svg>
          <span>{{ t("popup.remote.executeOnMac", { mac: facePage.remoteHostName.value }) }}</span>
        </div>
        <div
          v-if="facePage.isRemote.value && facePage.remoteBodyState.value !== 'ready'"
          class="remote-body-banner"
          :class="{ failed: facePage.remoteBodyState.value === 'failed' }"
          data-testid="remote-body-banner"
          :role="facePage.remoteBodyState.value === 'failed' ? 'alert' : 'status'"
        >
          <span>
            {{
              facePage.remoteBodyState.value === "failed"
                ? t("popup.remote.bodyFailed", { mac: facePage.remoteHostName.value, error: facePage.remoteBodyError.value || "" })
                : t("popup.remote.bodyLoading", { mac: facePage.remoteHostName.value })
            }}
          </span>
          <button
            v-if="facePage.remoteBodyState.value === 'failed'"
            type="button"
            class="remote-body-retry"
            @click="facePage.retryRemoteBody()"
          >
            {{ t("popup.remote.retryLoad") }}
          </button>
        </div>
        <!-- A question that came through away mode says why, with a one-click way out (spec D21). -->
        <EscalatedNotice v-if="!facePage.isConfirm.value" />
        <!-- A question that came up with what an abandoned ask of the same question was holding says so (docs/specs/popup-draft-on-cancel.md D7). -->
        <DraftNotice v-if="!facePage.isConfirm.value" />
      </MemberProvider>
    </template>
    <template #find-bar>
      <FindBar v-if="visitFind && find.findActive.value && find.findScope.value === 'question'"
        :find="find" :preview-open="previewOwnerId != null" />
      <MemberProvider v-else-if="!visitFind && face" :key="face.id" :contexts="face.contexts">
        <FindBar v-if="find.findActive.value && find.findScope.value === 'question'"
          :find="find" :preview-open="facePage.previewOpen.value" />
      </MemberProvider>
    </template>
    <template #status>
      <MemberProvider v-if="face" :key="face.id" :contexts="face.contexts">
        <p v-if="updating" class="popup-connection-notice" role="status">{{ t("popup.inbox.updating") }}</p>
        <p v-if="facePage.submissionError.value && !(facePage.isNote.value && flatNotes)" class="status-error popup-submission-error" :class="{ 'has-remote-dismiss': facePage.isRemote.value }" role="alert">
          <span>{{ t("popup.inbox.submitError", { message: facePage.submissionError.value }) }}</span>
          <button
            v-if="facePage.isRemote.value"
            type="button"
            class="remote-dismiss-btn"
            :disabled="facePage.dismissingRemote.value"
            @click="facePage.dismissRemoteLocally()"
          >
            {{ t("popup.remote.dismissLocally") }}
          </button>
        </p>
        <!-- What became of files dropped on a standalone popup (an inbox page shows its own notice). -->
        <p v-if="facePage.dropNotice.value" class="drop-notice" :data-level="facePage.dropNotice.value.level" :role="facePage.dropNotice.value.level === 'warn' ? 'alert' : 'status'">{{ facePage.dropNotice.value.text }}</p>
      </MemberProvider>
    </template>
    <template #content>
      <SessionHistoryThread
        v-if="face"
        ref="sessionHistoryRef"
        :history="facePage.sessionHistory"
        :request-id="face.id"
        :content-el="contentEl"
        :current-created-at-ms="facePage.createdAtMs.value"
        :agent-kind="facePage.agentKind.value"
        :agent-label="facePage.agentLabel.value"
        :source-name="facePage.sourceName.value"
        :open-history-window="facePage.openHistoryWindow"
        @far-above-change="historyFarAbove = $event"
      />
      <QuestionSkipLink v-if="answerShown && questionId && flatNotes && actionRepresentative"
        @activate="actionRepresentative.contexts.ctx.skipToQuestion()" />
      <DevVerificationBanner v-if="development" :info="development" />
      <MemberProvider v-for="(member, index) in regions" :key="member.id" :contexts="member.contexts">
        <ConfirmPane v-if="member.ctx.isConfirm.value" />
        <NoteBody v-else-if="member.ctx.isNote.value" :grouped="flatNotes" :last="index === regions.length - 1" :dock-target-id="noteDockTargetId" :reply-is-entering="replyIsEntering" />
        <template v-else>
          <PageCardHead v-if="member.memberAttrs && flatNotes" kind="ask" v-bind="member.memberAttrs" />
          <MessageSection :member-attrs="member.memberAttrs" :tools-in-head="workspace && !!member.memberAttrs && flatNotes" />
          <QuestionCards v-if="member.ctx.verticalMode.value" :member-attrs="member.memberAttrs" :dock-target-id="noteDockTargetId" />
          <SequentialPane v-else :member-attrs="member.memberAttrs" :dock-target-id="noteDockTargetId" />
        </template>
        <p v-if="member.ctx.pageCancelError.value" class="status-error page-cancel-error" role="alert" :data-cancel-error="member.id">
          {{ t(member.ctx.isNote.value ? 'popup.pageCancel.noteError' : 'popup.pageCancel.askError', { message: member.ctx.pageCancelError.value }) }}
        </p>
      </MemberProvider>
      <MemberProvider v-if="face && !page.isConfirm.value && (!development || development.testProfile)"
        :key="face.id" :contexts="face.contexts">
        <TodoSection :class="{ 'ng-question-enter': questionIsEntering(face.id) }" />
      </MemberProvider>
      <p v-if="waitingForQuestion && questionError" class="status-error question-status" role="alert">
        {{ t("popup.loadError", { msg: questionError }) }}
      </p>
      <p v-else-if="waitingForQuestion" class="status-loading question-status" role="status">{{ t("popup.loading") }}</p>
    </template>
    <template #floating>
      <SessionHistoryPullHeader
        v-if="canPullSessionHistory"
        :visible="historyPull.visible.value"
        :armed="historyPull.armed.value"
        :progress="historyPull.progress.value"
        :opacity="historyPull.opacity.value"
        :visual-y="historyPull.visualY.value"
        :device="historyPull.device.value"
        :older="historyPull.older.value"
        :stage-top-px="historyPull.stageTopPx.value"
      />
      <Transition name="sh-return-fade">
        <button
          v-if="historyFarAbove && facePage.sessionHistory.open.value"
          type="button"
          class="sh-return-capsule"
          data-find-skip
          @click="sessionHistoryRef?.scrollToCurrent(true)"
        >
          <svg viewBox="0 0 24 24" aria-hidden="true"><path d="M12 5v14M6 13l6 6 6-6" /></svg>
          <span>{{ t("popup.sessionHistory.backToCurrent") }}</span>
        </button>
      </Transition>
    </template>
    <template #composer-dock>
      <ComposerDock v-if="noteDockTargetId" :owner="dockOwner" :target-id="noteDockTargetId" />
      <MemberProvider v-else-if="actionRepresentative" :key="actionRepresentative.id" :contexts="actionRepresentative.contexts">
        <ComposerDock v-if="!page.isConfirm.value" :owner="page" :target-id="page.composerDockTargetId" />
      </MemberProvider>
    </template>
    <template #armed-bar>
      <MemberProvider v-if="actionRepresentative" :key="actionRepresentative.id" :contexts="actionRepresentative.contexts">
        <!-- A quick-reply directive waits here until Send (spec D19). -->
        <ArmedDirectiveBar v-if="!page.isConfirm.value" />
      </MemberProvider>
    </template>
    <template #file-input>
      <MemberProvider v-for="member in regions" :key="member.id" :contexts="member.contexts">
        <input
          :ref="(el) => setFileRef(member.ctx, el as HTMLInputElement | null)"
          type="file"
          accept="image/*"
          multiple
          hidden
          :disabled="member.ctx.noteReplyDisabled.value"
          @change="member.ctx.onFileChange"
        />
      </MemberProvider>
    </template>
    <template #footer>
      <PopupFooter v-if="actionRepresentative || waitingForQuestion" :member="actionRepresentative" :question-is-multi="questionIsMulti" />
    </template>
    <template #preview>
      <MemberProvider
        v-if="previewOwnerId != null || face"
        :key="previewProviderKey"
        :contexts="previewOwner.contexts"
        :attachment-panel="previewPanelOverride"
      >
        <PopupMemberPreview :layout="shownPreview" />
      </MemberProvider>
    </template>
    <template #annotation-layer>
      <MemberProvider v-for="member in regions" :key="member.id" :contexts="member.contexts">
        <!-- Notes on the Agent's text: the button beside a selection and the editor float over the whole window. -->
        <AnnotationLayer v-if="!member.ctx.isConfirm.value" />
      </MemberProvider>
    </template>
    <template #overlays>
      <MemberProvider v-if="face" :key="face.id" :contexts="face.contexts">
        <PopupOverlays />
      </MemberProvider>
    </template>
  </PopupFrame>
</template>

<style scoped>
.question-status { margin: var(--space-2) 0; }
.popup-connection-notice { margin: 0; padding: 8px 14px; color: var(--text-secondary); font-size: 12px; }
</style>
