<script setup lang="ts">
// Provide the request context and fill the frame's regions with the request's components.
import { useI18n } from "vue-i18n";
import { computed, onBeforeUnmount, onMounted, ref, watchEffect } from "vue";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { type PopupScope } from "./popup/usePopupCore";
import { createPopupContext } from "./popup/context";
import { frozenMainStyle, usePreviewDivider } from "./popup/usePreviewDivider";
import PopupFrame from "./popup/PopupFrame.vue";
import PopupNavbar from "./popup/PopupNavbar.vue";
import DevVerificationBanner from "./popup/DevVerificationBanner.vue";
import FindBar from "./popup/FindBar.vue";
import ConfirmPane from "./popup/ConfirmPane.vue";
import MessageSection from "./popup/MessageSection.vue";
import QuestionCards from "./popup/QuestionCards.vue";
import SequentialPane from "./popup/SequentialPane.vue";
import TodoSection from "./popup/TodoSection.vue";
import ComposerDock from "./popup/ComposerDock.vue";
import ArmedDirectiveBar from "./popup/ArmedDirectiveBar.vue";
import EscalatedNotice from "./popup/EscalatedNotice.vue";
import DraftNotice from "./popup/DraftNotice.vue";
import PopupFooter from "./popup/PopupFooter.vue";
import PopupOverlays from "./popup/PopupOverlays.vue";
import AttachmentPreviewPanel from "./popup/AttachmentPreviewPanel.vue";
import AnnotationLayer from "./popup/AnnotationLayer.vue";
import NoteGroupStack from "./popup/NoteGroupStack.vue";
import NoteGroupCardHead from "./popup/NoteGroupCardHead.vue";
import NoteReplySlot from "./popup/NoteReplySlot.vue";
import "./popup/popup.css";

const props = defineProps<{ scope?: PopupScope }>();
const ctx = createPopupContext(props.scope);
defineExpose({ ctx });
const { t } = useI18n();
const updating = ref(false);
let connectionListener: UnlistenFn | undefined;
let disposed = false;
onMounted(async () => {
  if (props.scope) return;
  const unlisten = await listen<boolean>("popup-connection", event => {
    updating.value = event.payload;
  });
  if (disposed) unlisten();
  else connectionListener = unlisten;
});
onBeforeUnmount(() => {
  disposed = true;
  connectionListener?.();
});

const {
  request,
  confirmRequest,
  isConfirm,
  noteReplyDisabled,
  loadError,
  submissionError,
  cmdHeld,
  flashing,
  verticalMode,
  onGroupPage,
  dropHint,
  dropNotice,
  contentRef,
  fileRef,
  onScroll,
  onContentWheel,
  onMarkdownContentUpdated,
  onDrop,
  onBackgroundClick,
  onFileChange,
  previewLayout,
  previewOpen,
  previewTransition,
  resizePreview,
  findActive,
  findScope,
  noteFindInteraction,
} = ctx;

// A note group page (docs/specs/agent-note-groups.md): the oldest note's page is the shell; every note's card, this one's
// included, is drawn into a slot of it, and the floating layers of the cards go to the shell's root.
const group = props.scope?.group;
const layerHostEl = ref<HTMLElement | null>(null);
const isGroupShell = computed(() => !!group && group.onPage.value && group.isShell.value);
const cardSlot = computed(() => (group?.onPage.value ? group.slot.value : null));
const layerHost = computed(() => (group?.onPage.value && !group.isShell.value ? group.layerHost.value : null));
watchEffect(onCleanup => {
  if (!group || !isGroupShell.value || !contentRef.value || !layerHostEl.value) return;
  onCleanup(group.claimPage(contentRef.value, layerHostEl.value));
});

// The window has one attachment panel. On a group page it is the card's that opened it, whichever card that is.
const shownPreview = computed(() => (isGroupShell.value && group!.previewLayout.value) || previewLayout.value);
const shellStyle = computed(() => {
  const allocation = props.scope?.layout?.value;
  const fixed = !!allocation?.canvas && allocation.canvas.frozen !== false;
  const open = shownPreview.value.side !== "closed";
  return { gridTemplateColumns: open
    ? `${allocation?.mainWidth ?? shownPreview.value.mainWidth}px 6px ${fixed ? `${allocation!.previewWidth}px` : "minmax(0, 1fr)"}`
    : fixed ? `${allocation!.mainWidth}px` : "minmax(0, 1fr)",
    gridTemplateRows: "minmax(0, 1fr)", gridTemplateAreas: open ? "'main divider preview'" : "'main'" };
});
const mainTransitionStyle = computed(() => frozenMainStyle(previewTransition.value));
const { beginDivider } = usePreviewDivider({ mainWidth: () => previewLayout.value.mainWidth, resize: resizePreview });
</script>

<template>
  <div v-if="!request && !confirmRequest" class="popup popup-status">
    <p v-if="loadError" class="status-error">
      {{ t("popup.loadError", { msg: loadError }) }}
    </p>
    <p v-else class="status-loading">{{ t("popup.loading") }}</p>
  </div>

  <PopupFrame
    v-else
    :shell-style="shellStyle"
    :main-transition-style="mainTransitionStyle"
    :cmd-held="cmdHeld"
    :note-find-interaction="noteFindInteraction"
    :on-drop="onDrop"
    :on-background-click="onBackgroundClick"
    :set-content-ref="(el) => (contentRef = el)"
    :on-scroll="onScroll"
    :on-content-wheel="onContentWheel"
    :on-markdown-content-updated="onMarkdownContentUpdated"
  >
    <template #flash-overlay>
      <div v-if="flashing" class="flash-overlay" aria-hidden="true"></div>
    </template>
    <template #drop-hint>
      <!-- Files over the answer area (inbox): a dashed frame and a pill that says where they will go. -->
      <Transition name="drop-hint">
        <div v-if="dropHint" class="drop-hint" aria-hidden="true"><span>{{ dropHint }}</span></div>
      </Transition>
    </template>
    <template #navbar>
      <PopupNavbar />
    </template>
    <template #notices>
      <!-- A question that came through away mode says why, with a one-click way out (spec D21). -->
      <EscalatedNotice v-if="!isConfirm" />
      <!-- A question that came up with what an abandoned ask of the same question was holding says so (docs/specs/popup-draft-on-cancel.md D7). -->
      <DraftNotice v-if="!isConfirm" />
    </template>
    <template #find-bar>
      <FindBar v-if="findActive && findScope === 'question'" />
    </template>
    <template #status>
      <p v-if="updating" class="popup-connection-notice" role="status">{{ t("popup.inbox.updating") }}</p>
      <p v-if="submissionError && !onGroupPage" class="status-error popup-submission-error" role="alert">{{ t("popup.inbox.submitError", { message: submissionError }) }}</p>
      <!-- What became of files dropped on a standalone popup (an inbox page shows its own notice). -->
      <p v-if="dropNotice" class="drop-notice" :data-level="dropNotice.level" :role="dropNotice.level === 'warn' ? 'alert' : 'status'">{{ dropNotice.text }}</p>
    </template>
    <template #content>
      <DevVerificationBanner v-if="request?.message.development" :info="request.message.development" />
      <ConfirmPane v-if="isConfirm" />
      <template v-else>
        <!-- On a note group page the shell draws a slot for every card; the cards' pieces go there, from every member, the shell's own included. -->
        <NoteGroupStack v-if="isGroupShell && group" :group="group" />
        <Teleport :to="cardSlot" :disabled="!cardSlot">
          <template v-if="onGroupPage">
            <NoteGroupCardHead />
            <MessageSection />
            <NoteReplySlot />
          </template>
          <template v-else>
            <MessageSection />
            <QuestionCards v-if="verticalMode" />
            <SequentialPane v-else />
          </template>
        </Teleport>
        <!-- Todos follow the last question. A note group page has one section at the end, supplied by the shell. -->
        <TodoSection v-if="(!cardSlot || isGroupShell) && (!request?.message.development || !!request?.message.development?.testProfile)" />
      </template>
    </template>
    <template #composer-dock>
      <ComposerDock v-if="!isConfirm" />
    </template>
    <template #armed-bar>
      <!-- A quick-reply directive waits here until Send (spec D19). -->
      <ArmedDirectiveBar v-if="!isConfirm" />
    </template>
    <template #file-input>
      <input
        :ref="(el) => (fileRef = el as HTMLInputElement | null)"
        type="file"
        accept="image/*"
        multiple
        hidden
        :disabled="noteReplyDisabled"
        @change="onFileChange"
      />
    </template>
    <template #footer>
      <PopupFooter />
    </template>
    <template #preview>
      <!-- A card on a note group page draws its panel in the shell's grid, which has the window's one panel column (H17). -->
      <Teleport :to="layerHost" :disabled="!layerHost">
        <div v-if="previewLayout.side !== 'closed'" class="attachment-preview-divider horizontal" role="separator" tabindex="0"
          :aria-label="t('popup.preview.resize')" aria-orientation="vertical"
          @pointerdown.prevent="beginDivider"
          @keydown.left.prevent="resizePreview(previewLayout.mainWidth - 20)"
          @keydown.right.prevent="resizePreview(previewLayout.mainWidth + 20)"
        />
        <AttachmentPreviewPanel v-if="previewOpen && previewLayout.side !== 'closed' && !isConfirm" />
      </Teleport>
    </template>
    <template #annotation-layer>
      <!-- Notes on the Agent's text: the button beside a selection and the editor float over the whole window. -->
      <Teleport :to="layerHost" :disabled="!layerHost">
        <AnnotationLayer v-if="!isConfirm" />
      </Teleport>
    </template>
    <template #layer-host>
      <!-- Where the other cards' floating layers go while this is the shell of a note group page. -->
      <div v-if="isGroupShell" ref="layerHostEl" class="note-group-layers"></div>
    </template>
    <template #overlays>
      <PopupOverlays />
    </template>
  </PopupFrame>
</template>

<style scoped>
.popup-connection-notice { margin: 0; padding: 8px 14px; color: var(--text-secondary); font-size: 12px; }
</style>
