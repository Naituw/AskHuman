<script setup lang="ts">
import { useI18n } from "vue-i18n";
import { computed, defineComponent, h, onBeforeUnmount, ref, watch, watchEffect } from "vue";
import { usePopupContext, type PopupMemberEntry } from "./context";
import { noteMemberOf, type NoteGroupLink } from "./noteGroupLink";
import type { NoteVisitFind } from "./noteVisitFind";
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
import NoteGroupStack from "./NoteGroupStack.vue";
import NoteBody from "./NoteBody.vue";
import "./popup.css";

const props = defineProps<{ members: readonly PopupMemberEntry[]; representativeId: string; updating?: boolean; visitFind?: NoteVisitFind }>();
const { t } = useI18n();

const representative = computed(() => props.members.find(member => member.id === props.representativeId)!);
const page = computed(() => representative.value.contexts.ctx);
const readyMembers = computed(() => props.members.filter(({ contexts: { ctx } }) => ctx.request.value || ctx.confirmRequest.value));
const readyRepresentative = computed(() => readyMembers.value.find(member => member.id === props.representativeId));
// Loading and errors occupy the page only before its first card.
const hasDisplayedCard = computed((displayed = false) => displayed || readyMembers.value.length > 0);

const contentEl = ref<HTMLElement | null>(null);
function setContentRef(el: HTMLElement | null) {
  contentEl.value = el;
  if (props.visitFind) props.visitFind.contentRef.value = el;
}
const renderedCores = computed(() => readyMembers.value.map(member => member.contexts.ctx));
// Bind the shared scroller after the frame patches and before the cores' nextTick readiness callbacks.
watch([renderedCores, contentEl], ([cores, el], [previous]) => {
  for (const ctx of previous) {
    if (!cores.includes(ctx)) ctx.contentRef.value = null;
  }
  for (const ctx of cores) ctx.contentRef.value = el;
}, { flush: "post" });
onBeforeUnmount(() => {
  for (const ctx of renderedCores.value) ctx.contentRef.value = null;
});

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

// Legacy note groups still draw their cards and floating layers into the oldest note's shell.
function isGroupShell(group?: NoteGroupLink) {
  return group?.onPage.value && group.isShell.value;
}
const regions = computed(() => readyMembers.value.map(member => {
  const group = member.scope?.group;
  return {
    ...member,
    ctx: member.contexts.ctx,
    group,
    isGroupShell: isGroupShell(group),
    cardSlot: group?.onPage.value ? group.slot.value : null,
    layerHost: group?.onPage.value && !group.isShell.value ? group.layerHost.value : null,
  };
}));
const NoteGroupLayerHost = defineComponent(() => {
  const { contentRef, noteGroup } = usePopupContext();
  const layerHostEl = ref<HTMLElement | null>(null);
  watchEffect(onCleanup => {
    if (!noteGroup || !isGroupShell(noteGroup) || !contentRef.value || !layerHostEl.value) return;
    onCleanup(noteGroup.claimPage(contentRef.value, layerHostEl.value));
  });
  return () => isGroupShell(noteGroup) ? h("div", { ref: layerHostEl, class: "note-group-layers" }) : null;
});

// The window has one attachment panel. A legacy group shell uses its group's delegated layout.
const previewOwner = computed(() => readyMembers.value.find(({ contexts: { ctx } }) =>
  ctx.previewLayout.value.side !== "closed" || ctx.previewTransition.value
) ?? representative.value);
const shownPreview = computed(() => {
  const group = representative.value.scope?.group;
  return (isGroupShell(group) && group!.previewLayout.value) || previewOwner.value.contexts.ctx.previewLayout.value;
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
const mainTransitionStyle = computed(() => frozenMainStyle(previewOwner.value.contexts.ctx.previewTransition.value));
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
    :main-transition-style="mainTransitionStyle"
    :cmd-held="page.cmdHeld.value"
    :note-find-interaction="page.noteFindInteraction"
    :on-drop="page.onDrop"
    :on-background-click="page.onBackgroundClick"
    :set-content-ref="setContentRef"
    :on-scroll="page.onScroll"
    :on-content-wheel="page.onContentWheel"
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
        :find="find" :preview-open="previewOwner.contexts.ctx.previewOpen.value" />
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
      <MemberProvider v-for="member in regions" :key="member.id" :contexts="member.contexts">
        <!-- A page has one banner: the representative's. -->
        <DevVerificationBanner v-if="member.id === representativeId && member.ctx.request.value?.message.development" :info="member.ctx.request.value.message.development" />
        <ConfirmPane v-if="member.ctx.isConfirm.value" />
        <template v-else>
          <!-- The legacy shell draws a slot for each card, including its own. -->
          <NoteGroupStack v-if="member.isGroupShell && member.group" :group="member.group" />
          <Teleport :to="member.cardSlot" :disabled="!member.cardSlot">
            <NoteBody v-if="member.ctx.isNote.value" />
            <template v-else>
              <MessageSection />
              <QuestionCards v-if="member.ctx.verticalMode.value" />
              <SequentialPane v-else />
            </template>
          </Teleport>
          <!-- Todos follow the last question. A note group page has one section at the end, supplied by the shell. -->
          <TodoSection v-if="(!member.cardSlot || member.isGroupShell) && (!member.ctx.request.value?.message.development || !!member.ctx.request.value.message.development.testProfile)" />
        </template>
      </MemberProvider>
    </template>
    <template #composer-dock>
      <MemberProvider v-if="readyRepresentative" :key="readyRepresentative.id" :contexts="readyRepresentative.contexts">
        <ComposerDock v-if="!page.isConfirm.value" />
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
          :ref="(el) => (member.ctx.fileRef.value = el as HTMLInputElement | null)"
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
      <MemberProvider v-for="member in regions" :key="member.id" :contexts="member.contexts">
        <PopupMemberPreview :layer-host="member.layerHost" />
      </MemberProvider>
    </template>
    <template #annotation-layer>
      <MemberProvider v-for="member in regions" :key="member.id" :contexts="member.contexts">
        <!-- Notes on the Agent's text: the button beside a selection and the editor float over the whole window. -->
        <Teleport :to="member.layerHost" :disabled="!member.layerHost">
          <AnnotationLayer v-if="!member.ctx.isConfirm.value" />
        </Teleport>
      </MemberProvider>
    </template>
    <template #layer-host>
      <MemberProvider v-for="member in regions" :key="member.id" :contexts="member.contexts">
        <NoteGroupLayerHost v-if="member.group" />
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
