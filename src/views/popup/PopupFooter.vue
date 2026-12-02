<script setup lang="ts">
// 页脚区（多根组件）：设置向导提示条 + 三种底部按钮排布（多题导航 / 单题发送 / 确认提交）。
import { useI18n } from "vue-i18n";
import { computed } from "vue";
import { primaryShortcutLabel } from "../../lib/platform";
import AnnotationChip from "./AnnotationChip.vue";
import NoteFooter from "./NoteFooter.vue";
import NoteGroupAnnotationChip from "./NoteGroupAnnotationChip.vue";
import PopupLaterButton from "./PopupLaterButton.vue";
import QuickReplyMenu from "./QuickReplyMenu.vue";
import { usePopupContext } from "./context";

const { t } = useI18n();
const cancelShortcut = primaryShortcutLabel("w");
const previousShortcut = primaryShortcutLabel("[");
const {
  request,
  popupActive,
  isNote,
  noteAction,
  showWakeConfirm,
  dismissWakeConfirm,
  confirmWake,
  isConfirm,
  isMulti,
  verticalMode,
  setupHint,
  setupHintAct,
  setupHintDismiss,
  submitting,
  requestCancel,
  canCancelMixedPage,
  cancelKeyHint,
  canGoPrev,
  goPrev,
  goNext,
  actionQuestionIndex,
  total,
  onLastQuestion,
  submitShowsCmdEnter,
  submitKeyLabel,
  submitPrimary,
  nextPrimary,
  lastSeen,
  allViewed,
  canSubmit,
  mixedSend,
  canSendMixedPage,
  mixedPageSending,
  mixedSendKey,
  picturesPending,
  submit,
  confirmRequest,
  confirmCanSubmit,
  submitConfirm,
  requestConfirmClose,
  armedDirective,
  noteGroup,
} = usePopupContext();
const page = computed(() => noteGroup?.onNotePage.value ? noteGroup : null);
const sending = computed(() => submitting.value || mixedPageSending.value);
const mixedCommitHint = computed(() => canSendMixedPage.value && mixedSendKey.value === "submit");
const noteLabel = computed(() => {
  const action = page.value ? page.value.action.value : noteAction.value;
  if (page.value ? page.value.sending.value : submitting.value) return t("popup.inbox.sending");
  return page.value && action === "received" ? t("popup.note.receivedAll") : t(`popup.note.${action}`);
});
</script>

<template>
  <!-- 设置向导提示条：指向仍有未决问题的向导页（v1：未配置 IM 渠道时的一次性提示）；向导自己的测试提问上不显示 -->
  <div v-if="setupHint && !isNote && !request?.setupProbe" class="setup-hint" data-testid="setup-hint">
    <span class="setup-hint-text">{{ t(`popup.setupHint.${setupHint.id}.text`) }}</span>
    <button class="setup-hint-action" type="button" data-testid="setup-hint-action" @click="setupHintAct">
      {{ t(`popup.setupHint.${setupHint.id}.action`) }}
    </button>
    <button
      class="setup-hint-close"
      type="button"
      data-testid="setup-hint-dismiss"
      :title="t(`popup.setupHint.${setupHint.id}.dismiss`)"
      @click="setupHintDismiss"
    >
      <svg viewBox="0 0 12 12" width="10" height="10" aria-hidden="true">
        <line x1="2" y1="2" x2="10" y2="10" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" />
        <line x1="10" y1="2" x2="2" y2="10" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" />
      </svg>
    </button>
  </div>

  <!-- A note has nothing to cancel, but like any request it can wait: "answer later" sits where a question's does. The same
       footer serves a page of notes: its button then acts on every card. -->
  <NoteFooter
    v-if="isNote"
    :action="page ? page.action.value : noteAction"
    :label="noteLabel"
    :busy="page ? page.sending.value : submitting"
    :disabled="page ? page.busy.value : submitting || picturesPending"
    :key-label="page && page.keyOnFinish.value ? null : submitKeyLabel"
    :wake-open="page ? page.wakeOpen.value : showWakeConfirm"
    :active="popupActive"
    @send="page ? page.sendPage() : submit()"
    @dismiss-wake="page ? page.dismissWake() : dismissWakeConfirm()"
    @confirm-wake="page ? page.confirmWake() : confirmWake()"
  >
    <template #later><PopupLaterButton /></template>
    <template #notes><NoteGroupAnnotationChip v-if="page" /><AnnotationChip v-else /></template>
  </NoteFooter>

  <!-- 多问题底部：取消(左) + 上一个/下一个/提交(右) -->
  <div v-else-if="!isConfirm && isMulti" class="footer" data-tauri-drag-region>
    <button class="btn" type="button" :disabled="mixedSend ? !canCancelMixedPage : submitting"
      :data-page-cancel-trigger="mixedSend ? '' : undefined" @mousedown.left="mixedSend && $event.preventDefault()" @click="requestCancel">
      {{ t("common.cancel") }} <kbd v-if="cancelKeyHint" class="sc">{{ cancelShortcut }}</kbd>
    </button>
    <PopupLaterButton :busy="mixedPageSending" />
    <span class="spacer"></span>
    <QuickReplyMenu />
    <NoteGroupAnnotationChip v-if="mixedSend" />
    <AnnotationChip v-else />
    <!-- An armed directive is a commit: the navigation gives way to one button that says what Send will do. -->
    <button
      v-if="armedDirective"
      class="btn btn-primary qr-send"
      type="button"
      :disabled="mixedSend ? !canSendMixedPage : submitting || picturesPending"
      @click="submit"
    >
      {{ sending ? t("popup.inbox.sending") : t(`popup.quickReply.send.${armedDirective.kind}`) }}
      <kbd v-if="!mixedSend || mixedCommitHint" class="sc">{{ submitKeyLabel }}</kbd>
    </button>
    <button
      v-if="!armedDirective"
      class="btn"
      type="button"
      :disabled="submitting || !canGoPrev"
      @mousedown.prevent
      @click="goPrev"
    >
      {{ t("popup.prev") }} <kbd v-if="canGoPrev" class="sc">{{ previousShortcut }}</kbd>
    </button>
    <button
      v-if="!armedDirective"
      class="btn"
      :class="{ 'btn-primary': nextPrimary }"
      type="button"
      :disabled="submitting || actionQuestionIndex === total - 1"
      @mousedown.prevent
      @click="goNext"
    >
      {{ t("popup.next") }}
      <kbd v-if="mixedSend ? !submitting && mixedSendKey === 'next' : !onLastQuestion && !submitShowsCmdEnter" class="sc">{{ submitKeyLabel }}</kbd>
    </button>
    <button
      v-if="!armedDirective && (verticalMode ? lastSeen : allViewed)"
      class="btn"
      :class="{ 'btn-primary': submitPrimary }"
      type="button"
      :disabled="mixedSend ? !canSendMixedPage : submitting || !canSubmit"
      @click="submit"
    >
      {{ sending ? t("popup.inbox.sending") : t("common.submit") }}
      <kbd v-if="mixedSend ? mixedCommitHint : submitShowsCmdEnter" class="sc">{{ submitKeyLabel }}</kbd>
    </button>
  </div>

  <!-- 单问题底部：取消(左) + 发送(右) -->
  <div v-else-if="!isConfirm" class="footer" data-tauri-drag-region>
    <button class="btn" type="button" :disabled="mixedSend ? !canCancelMixedPage : submitting"
      :data-page-cancel-trigger="mixedSend ? '' : undefined" @mousedown.left="mixedSend && $event.preventDefault()" @click="requestCancel">
      {{ t("common.cancel") }} <kbd v-if="cancelKeyHint" class="sc">{{ cancelShortcut }}</kbd>
    </button>
    <PopupLaterButton :busy="mixedPageSending" />
    <span class="spacer"></span>
    <QuickReplyMenu />
    <NoteGroupAnnotationChip v-if="mixedSend" />
    <AnnotationChip v-else />
    <button
      class="btn btn-primary"
      :class="{ 'qr-send': !!armedDirective }"
      type="button"
      :disabled="mixedSend ? !canSendMixedPage : submitting || !canSubmit"
      @click="submit"
    >
      {{
        sending
          ? t("popup.inbox.sending")
          : armedDirective
            ? t(`popup.quickReply.send.${armedDirective.kind}`)
            : t("popup.send")
      }}
      <kbd v-if="!mixedSend || mixedCommitHint" class="sc">{{ submitKeyLabel }}</kbd>
    </button>
  </div>

  <div v-else class="footer" data-tauri-drag-region>
    <button class="btn" type="button" :disabled="submitting" @click="requestConfirmClose">
      {{ t("common.cancel") }} <kbd v-if="cancelKeyHint" class="sc">{{ cancelShortcut }}</kbd>
    </button>
    <PopupLaterButton />
    <span class="spacer"></span>
    <button
      class="btn btn-primary"
      type="button"
      :disabled="!confirmCanSubmit"
      @click="submitConfirm"
    >
      {{ submitting ? t("popup.inbox.submitting") : confirmRequest?.presentation.submitLabel ?? t("common.submit") }}
      <kbd class="sc">{{ submitKeyLabel }}</kbd>
    </button>
  </div>
</template>
