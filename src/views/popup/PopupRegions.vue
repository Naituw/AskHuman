<script setup lang="ts">
import { useI18n } from "vue-i18n";
import { computed, onBeforeUnmount, ref, watch } from "vue";
import { type PopupContext, type PopupMemberEntry } from "./context";
import { noteMemberOf } from "./noteGroupLink";
import type { NoteVisitFind } from "./noteVisitFind";
import { useNoteVisitLayout } from "./useNoteVisitLayout";
import { frozenMainStyle } from "./usePreviewDivider";
import MemberProvider from "./MemberProvider.vue";
import PopupFrame from "./PopupFrame.vue";
import PopupNavbar from "./PopupNavbar.vue";
import DevVerificationBanner from "./DevVerificationBanner.vue";
import FindBar from "./FindBar.vue";
import ConfirmPane from "./ConfirmPane.vue";
import MessageSection from "./MessageSection.vue";
import QuestionCards from "./QuestionCards.vue";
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
import "./popup.css";

const props = defineProps<{
  members: readonly PopupMemberEntry[]; representativeId: string; updating?: boolean; visitFind?: NoteVisitFind;
  // Undefined uses the standalone core, null means an inbox visit has no owner, and a string names the owner.
  previewOwnerId?: string | null;
  answerShown?: boolean;
}>();
const { t } = useI18n();

const representative = computed(() => props.members.find(member => member.id === props.representativeId)!);
const page = computed(() => representative.value.contexts.ctx);
const readyMembers = computed(() => props.members.filter(({ contexts: { ctx } }) => ctx.request.value || ctx.confirmRequest.value));
const readyRepresentative = computed(() => readyMembers.value.find(member => member.id === props.representativeId));
// Loading and errors occupy the page only before its first card.
const hasDisplayedCard = computed((displayed = false) => displayed || readyMembers.value.length > 0);

const contentEl = ref<HTMLElement | null>(null);
function setContentRef(el: HTMLElement | null) {
  const previous = contentEl.value;
  contentEl.value = el;
  if (props.visitFind && (el !== null || props.visitFind.contentRef.value === previous)) props.visitFind.contentRef.value = el;
}
const renderedCores = computed(() => readyMembers.value.map(member => member.contexts.ctx));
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

const regions = computed(() => readyMembers.value.map(member => ({ ...member, ctx: member.contexts.ctx })));
const flatNotes = computed(() => page.value.onGroupPage.value);
// Vue's disabled Teleports still resolve the target when they mount.
const noteDockTargetId = props.visitFind ? props.members[0].contexts.ctx.composerDockTargetId : undefined;
const dockOwner = computed(() => renderedCores.value.find(ctx => ctx.dockedComposerQ.value !== null) ?? page.value);
const development = computed(() => page.value.request.value?.message.development);

const visitLayout = computed(() => ({
  ids: readyMembers.value.map(member => member.id),
  flat: flatNotes.value,
  shown: !!props.visitFind && props.answerShown === true,
}));
const syncScroll = (top: number) => {
  for (const ctx of renderedCores.value) ctx.syncContentScrollTop(top);
};
const { replyIsEntering, consumeLayoutScroll, clearScrollMark, onContentKeydown, finishEntry } = useNoteVisitLayout(
  contentEl, visitLayout, ids => {
    for (const id of ids) readyMembers.value.find(member => member.id === id)!.contexts.ctx.suppressInitialComposerFocus();
  }, syncScroll,
);
watch(page, ctx => {
  if (props.visitFind && contentEl.value) ctx.syncContentScrollTop(contentEl.value.scrollTop);
}, { flush: "post" });

function onScroll(event: Event) {
  const top = contentEl.value!.scrollTop;
  if (consumeLayoutScroll(top)) syncScroll(top);
  else page.value.onScroll(event);
}
function onContentWheel(event: WheelEvent) {
  clearScrollMark();
  page.value.onContentWheel(event);
}

const previewOwner = computed(() => props.previewOwnerId == null
  ? representative.value
  : readyMembers.value.find(member => member.id === props.previewOwnerId)!);
const shownPreview = computed(() => {
  if (props.previewOwnerId === undefined) return page.value.previewLayout.value;
  const allocation = representative.value.scope!.layout!.value;
  return {
    side: props.previewOwnerId !== null && allocation && allocation.previewWidth > 0 ? allocation.limited ? "inside" : "right" : "closed",
    mainWidth: allocation?.mainWidth ?? page.value.previewLayout.value.mainWidth,
    revision: allocation?.revision ?? 0,
  } as const;
});
const shellStyle = computed(() => {
  const allocation = representative.value.scope?.layout?.value;
  const fixed = !!allocation?.canvas && allocation.canvas.frozen !== false;
  const open = shownPreview.value.side !== "closed";
  return { gridTemplateColumns: open
    ? `${allocation?.mainWidth ?? shownPreview.value.mainWidth}px 6px ${fixed ? `${allocation!.previewWidth}px` : "minmax(0, 1fr)"}`
    : fixed ? `${allocation!.mainWidth}px` : "minmax(0, 1fr)",
    gridTemplateRows: "minmax(0, 1fr)", gridTemplateAreas: open ? "'main divider preview'" : "'main'" };
});
const mainTransitionStyle = computed(() => frozenMainStyle(page.value.previewTransition.value));
const find = computed(() => props.visitFind ? props.visitFind.session : page.value.find.value);
</script>

<template>
  <div v-if="!hasDisplayedCard" class="popup popup-status">
    <p v-if="page.loadError.value" class="status-error">
      {{ t("popup.loadError", { msg: page.loadError.value }) }}
    </p>
    <p v-else class="status-loading">{{ t("popup.loading") }}</p>
  </div>

  <PopupFrame
    v-else
    :shell-style="shellStyle"
    :flat-notes="flatNotes"
    :main-transition-style="mainTransitionStyle"
    :cmd-held="page.cmdHeld.value"
    :note-find-interaction="page.noteFindInteraction"
    :on-drop="page.onDrop"
    :on-background-click="page.onBackgroundClick"
    :set-content-ref="setContentRef"
    :on-scroll="onScroll"
    :on-content-wheel="onContentWheel"
    :clear-layout-scroll="clearScrollMark"
    :on-content-keydown="onContentKeydown"
    :on-content-animation="finishEntry"
    :on-markdown-content-updated="onMarkdownContentUpdated"
  >
    <template #flash-overlay>
      <MemberProvider v-if="readyRepresentative" :key="readyRepresentative.id" :contexts="readyRepresentative.contexts">
        <div v-if="page.flashing.value" class="flash-overlay" aria-hidden="true"></div>
      </MemberProvider>
    </template>
    <template #drop-hint>
      <MemberProvider v-if="readyRepresentative" :key="readyRepresentative.id" :contexts="readyRepresentative.contexts">
        <!-- Files over the answer area (inbox): a dashed frame and a pill that says where they will go. -->
        <Transition name="drop-hint">
          <div v-if="page.dropHint.value" class="drop-hint" aria-hidden="true"><span>{{ page.dropHint.value }}</span></div>
        </Transition>
      </MemberProvider>
    </template>
    <template #navbar>
      <MemberProvider v-if="readyRepresentative" :key="readyRepresentative.id" :contexts="readyRepresentative.contexts">
        <PopupNavbar />
      </MemberProvider>
    </template>
    <template #notices>
      <MemberProvider v-if="readyRepresentative" :key="readyRepresentative.id" :contexts="readyRepresentative.contexts">
        <!-- A question that came through away mode says why, with a one-click way out (spec D21). -->
        <EscalatedNotice v-if="!page.isConfirm.value" />
        <!-- A question that came up with what an abandoned ask of the same question was holding says so (docs/specs/popup-draft-on-cancel.md D7). -->
        <DraftNotice v-if="!page.isConfirm.value" />
      </MemberProvider>
    </template>
    <template #find-bar>
      <FindBar v-if="visitFind && find.findActive.value && find.findScope.value === 'question'"
        :find="find" :preview-open="previewOwnerId != null" />
      <MemberProvider v-else-if="!visitFind && readyRepresentative" :key="readyRepresentative.id" :contexts="readyRepresentative.contexts">
        <FindBar v-if="find.findActive.value && find.findScope.value === 'question'"
          :find="find" :preview-open="page.previewOpen.value" />
      </MemberProvider>
    </template>
    <template #status>
      <MemberProvider v-if="readyRepresentative" :key="readyRepresentative.id" :contexts="readyRepresentative.contexts">
        <p v-if="updating" class="popup-connection-notice" role="status">{{ t("popup.inbox.updating") }}</p>
        <p v-if="page.submissionError.value && !page.onGroupPage.value" class="status-error popup-submission-error" role="alert">{{ t("popup.inbox.submitError", { message: page.submissionError.value }) }}</p>
        <!-- What became of files dropped on a standalone popup (an inbox page shows its own notice). -->
        <p v-if="page.dropNotice.value" class="drop-notice" :data-level="page.dropNotice.value.level" :role="page.dropNotice.value.level === 'warn' ? 'alert' : 'status'">{{ page.dropNotice.value.text }}</p>
      </MemberProvider>
    </template>
    <template #content>
      <DevVerificationBanner v-if="development" :info="development" />
      <MemberProvider v-for="(member, index) in regions" :key="member.id" :contexts="member.contexts">
        <ConfirmPane v-if="member.ctx.isConfirm.value" />
        <NoteBody v-else-if="member.ctx.isNote.value" :last="index === regions.length - 1" :dock-target-id="noteDockTargetId" :reply-is-entering="replyIsEntering" />
        <template v-else>
          <MessageSection />
          <QuestionCards v-if="member.ctx.verticalMode.value" />
          <SequentialPane v-else />
        </template>
      </MemberProvider>
      <MemberProvider v-if="readyRepresentative && !page.isConfirm.value && (!development || development.testProfile)"
        :key="readyRepresentative.id" :contexts="readyRepresentative.contexts">
        <TodoSection />
      </MemberProvider>
    </template>
    <template #composer-dock>
      <ComposerDock v-if="noteDockTargetId" :owner="dockOwner" :target-id="noteDockTargetId" />
      <MemberProvider v-else-if="readyRepresentative" :key="readyRepresentative.id" :contexts="readyRepresentative.contexts">
        <ComposerDock v-if="!page.isConfirm.value" :owner="page" :target-id="page.composerDockTargetId" />
      </MemberProvider>
    </template>
    <template #armed-bar>
      <MemberProvider v-if="readyRepresentative" :key="readyRepresentative.id" :contexts="readyRepresentative.contexts">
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
      <MemberProvider v-if="readyRepresentative" :key="readyRepresentative.id" :contexts="readyRepresentative.contexts">
        <PopupFooter />
      </MemberProvider>
    </template>
    <template #preview>
      <MemberProvider v-if="previewOwnerId != null || readyRepresentative" :key="previewOwner.id" :contexts="previewOwner.contexts">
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
      <MemberProvider v-if="readyRepresentative" :key="readyRepresentative.id" :contexts="readyRepresentative.contexts">
        <PopupOverlays />
      </MemberProvider>
    </template>
  </PopupFrame>
</template>

<style scoped>
.popup-connection-notice { margin: 0; padding: 8px 14px; color: var(--text-secondary); font-size: 12px; }
</style>
