<script setup lang="ts">
// 页脚区（多根组件）：设置向导提示条 + 三种底部按钮排布（多题导航 / 单题发送 / 确认提交）。
import { useI18n } from "vue-i18n";
import { ref, watch } from "vue";
import { primaryShortcutLabel } from "../../lib/platform";
import AnnotationChip from "./AnnotationChip.vue";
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
  picturesPending,
  submit,
  confirmRequest,
  confirmCanSubmit,
  submitConfirm,
  requestConfirmClose,
  armedDirective,
} = usePopupContext();
const wakeCancelButton = ref<HTMLButtonElement | null>(null);
const wakeSendButton = ref<HTMLButtonElement | null>(null);
let wakeReturnFocus: HTMLElement | null = null;
watch(wakeCancelButton, (button, previous) => {
  if (button) {
    wakeReturnFocus = document.activeElement as HTMLElement | null;
    button.focus();
  } else if (previous) {
    if (popupActive.value && !submitting.value) wakeReturnFocus?.focus({ preventScroll: true });
    wakeReturnFocus = null;
  }
}, { flush: "post" });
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

  <!-- A note has nothing to cancel, but like any request it can wait: "answer later" sits where a question's does. -->
  <div v-if="isNote" class="footer note-footer" data-tauri-drag-region>
    <PopupLaterButton />
    <span class="spacer"></span>
    <AnnotationChip />
    <button
      class="btn note-send"
      :class="noteAction === 'received' ? 'note-received' : 'btn-primary'"
      type="button"
      :disabled="submitting || picturesPending"
      @click="submit"
    >
      <svg v-if="noteAction === 'received'" class="note-check" viewBox="0 0 24 24" aria-hidden="true"><path d="m5 12.5 4.5 4.5L19 7" /></svg>
      {{ submitting ? t("popup.inbox.sending") : t(`popup.note.${noteAction}`) }}
      <kbd class="sc">{{ submitKeyLabel }}</kbd>
    </button>
    <template v-if="showWakeConfirm">
      <div class="qr-backdrop" @click="dismissWakeConfirm"></div>
      <section
        class="note-wake-confirm"
        role="alertdialog"
        aria-modal="true"
        :aria-label="t('popup.note.wakeTitle')"
        @keydown.tab.prevent="($event.target === wakeCancelButton ? wakeSendButton : wakeCancelButton)?.focus()"
      >
        <h3>{{ t("popup.note.wakeTitle") }}</h3>
        <p>{{ t("popup.note.wakeDescription") }}</p>
        <div class="note-wake-actions">
          <button ref="wakeCancelButton" class="btn" type="button" @click="dismissWakeConfirm">{{ t("common.cancel") }}</button>
          <button ref="wakeSendButton" class="btn btn-primary" type="button" @click="confirmWake">{{ t("popup.note.wakeSend") }}</button>
        </div>
      </section>
    </template>
  </div>

  <!-- 多问题底部：取消(左) + 上一个/下一个/提交(右) -->
  <div v-else-if="!isConfirm && isMulti" class="footer" data-tauri-drag-region>
    <button class="btn" type="button" :disabled="submitting" @click="requestCancel">
      {{ t("common.cancel") }} <kbd v-if="cancelKeyHint" class="sc">{{ cancelShortcut }}</kbd>
    </button>
    <PopupLaterButton />
    <span class="spacer"></span>
    <QuickReplyMenu />
    <AnnotationChip />
    <!-- An armed directive is a commit: the navigation gives way to one button that says what Send will do. -->
    <button
      v-if="armedDirective"
      class="btn btn-primary qr-send"
      type="button"
      :disabled="submitting || picturesPending"
      @click="submit"
    >
      {{ submitting ? t("popup.inbox.sending") : t(`popup.quickReply.send.${armedDirective.kind}`) }}
      <kbd class="sc">{{ submitKeyLabel }}</kbd>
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
      <kbd v-if="!onLastQuestion && !submitShowsCmdEnter" class="sc">{{ submitKeyLabel }}</kbd>
    </button>
    <button
      v-if="!armedDirective && (verticalMode ? lastSeen : allViewed)"
      class="btn"
      :class="{ 'btn-primary': submitPrimary }"
      type="button"
      :disabled="submitting || !canSubmit"
      @click="submit"
    >
      {{ submitting ? t("popup.inbox.sending") : t("common.submit") }}
      <kbd v-if="submitShowsCmdEnter" class="sc">{{ submitKeyLabel }}</kbd>
    </button>
  </div>

  <!-- 单问题底部：取消(左) + 发送(右) -->
  <div v-else-if="!isConfirm" class="footer" data-tauri-drag-region>
    <button class="btn" type="button" :disabled="submitting" @click="requestCancel">
      {{ t("common.cancel") }} <kbd v-if="cancelKeyHint" class="sc">{{ cancelShortcut }}</kbd>
    </button>
    <PopupLaterButton />
    <span class="spacer"></span>
    <QuickReplyMenu />
    <AnnotationChip />
    <button
      class="btn btn-primary"
      :class="{ 'qr-send': !!armedDirective }"
      type="button"
      :disabled="submitting || !canSubmit"
      @click="submit"
    >
      {{
        submitting
          ? t("popup.inbox.sending")
          : armedDirective
            ? t(`popup.quickReply.send.${armedDirective.kind}`)
            : t("popup.send")
      }}
      <kbd class="sc">{{ submitKeyLabel }}</kbd>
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
