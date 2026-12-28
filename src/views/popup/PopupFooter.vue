<script setup lang="ts">
import { computed } from "vue";
import { useI18n } from "vue-i18n";
import { primaryShortcutLabel } from "../../lib/platform";
import type { PopupMemberEntry } from "./context";
import { useWorkspace } from "./inboxWorkspace";
import AnnotationChip from "./AnnotationChip.vue";
import MemberProvider from "./MemberProvider.vue";
import PageAnnotationChip from "./PageAnnotationChip.vue";
import NoteWakeConfirm from "./NoteWakeConfirm.vue";
import PopupLaterButton from "./PopupLaterButton.vue";
import QuickReplyMenu from "./QuickReplyMenu.vue";

const props = defineProps<{ member?: PopupMemberEntry; questionIsMulti?: boolean }>();
const { t } = useI18n();
const workspace = useWorkspace();
const cancelShortcut = primaryShortcutLabel("w");
const previousShortcut = primaryShortcutLabel("[");
const action = computed(() => props.member?.contexts.ctx);
const note = computed(() => {
  const ctx = action.value;
  if (!ctx?.isNote.value) return null;
  const group = ctx.pageLink?.onNotePage.value ? ctx.pageLink : null;
  const kind = group ? group.action.value : ctx.noteAction.value;
  const busy = group ? group.sending.value : ctx.submitting.value;
  const wakeOpen = group ? group.wakeOpen.value : ctx.showWakeConfirm.value;
  const label = kind === "unavailable" ? (group ? "popup.send" : "popup.note.received")
    : group && kind === "received" ? "popup.note.receivedAll" : `popup.note.${kind}`;
  return {
    kind, busy, group,
    label: t(busy ? "popup.inbox.sending" : label),
    disabled: group ? group.busy.value : ctx.submitting.value || ctx.picturesPending.value || kind === "unavailable",
    key: wakeOpen || group?.keyOnFinish.value ? null : ctx.submitKeyLabel.value,
    send: group ? group.sendPage : ctx.submit,
    wakeOpen,
    dismissWake: group ? group.dismissWake : ctx.dismissWakeConfirm,
    confirmWake: group ? group.confirmWake : ctx.confirmWake,
    active: ctx.popupActive.value,
  };
});
const question = computed(() => action.value && !action.value.isNote.value && !action.value.isConfirm.value ? action.value : null);
const navigation = computed(() => question.value?.isMulti.value && !question.value.armedDirective.value);
const unanswered = computed(() => {
  const ctx = question.value;
  return ctx?.questions.value.flatMap((_, i) => ctx.isAnswered(i) ? [] : [i]) ?? [];
});
const unansweredHint = computed(() => t("popup.goToUnanswered", { n: unanswered.value.length }));

const setupHint = computed(() => action.value && !note.value && !action.value.request.value?.setupProbe
  ? action.value.setupHint.value : null);
const sendingLabel = computed(() => action.value?.submitting.value || action.value?.mixedPageSending.value ? t("popup.inbox.sending") : null);
const mixedKeyShown = computed(() => action.value?.canSendMixedPage.value && action.value.mixedSendKey.value === "submit");

const primary = computed(() => {
  const ctx = action.value;
  if (!ctx) {
    return { classes: "btn-primary", disabled: true, label: t(props.questionIsMulti ? "common.submit" : "popup.send") };
  }
  if (note.value) {
    const { kind, label, disabled, key, send } = note.value;
    return { classes: ["note-send", kind === "received" ? "note-received" : "btn-primary"], label, disabled, key, activate: send, mode: kind };
  }
  if (ctx.isConfirm.value) {
    return { classes: "btn-primary", disabled: !ctx.confirmCanSubmit.value,
      label: ctx.submitting.value ? t("popup.inbox.submitting") : ctx.confirmRequest.value?.presentation.submitLabel ?? t("common.submit"),
      key: ctx.submitKeyLabel.value, activate: ctx.submitConfirm };
  }
  if (navigation.value) {
    const showKey = ctx.mixedSend.value ? !ctx.submitting.value && ctx.mixedSendKey.value === "next"
      : !ctx.onLastQuestion.value && !ctx.submitShowsCmdEnter.value;
    return { classes: ctx.nextPrimary.value ? "btn-primary" : "", disabled: ctx.submitting.value || ctx.actionQuestionIndex.value === ctx.total.value - 1,
      label: t(workspace.value ? "popup.workspace.nextQuestion" : "popup.next"),
      key: showKey ? ctx.submitKeyLabel.value : null, activate: ctx.goNext };
  }
  const directive = ctx.armedDirective.value;
  const disabled = ctx.mixedSend.value ? !ctx.canSendMixedPage.value
    : ctx.submitting.value || (ctx.isMulti.value ? ctx.picturesPending.value : !ctx.canSubmit.value);
  return { classes: directive ? "btn-primary qr-send" : "btn-primary", disabled,
    label: sendingLabel.value ?? (directive ? t(`popup.quickReply.send.${directive.kind}`) : t("popup.send")),
    key: !ctx.mixedSend.value || mixedKeyShown.value ? ctx.submitKeyLabel.value : null, activate: ctx.submit,
    mode: directive?.kind, mixed: ctx.mixedSend.value };
});

function guardPress(read: () => { activate?: () => unknown; mode?: string; mixed?: boolean }) {
  let pressed: ReturnType<typeof read> | undefined;
  return {
    mousedown() { pressed = read(); },
    click(event: MouseEvent) {
      const current = read();
      const previous = pressed;
      pressed = undefined;
      // A pointer click can reach a retained button after its action changed. Keyboard and element.click() have no press.
      if (event.detail > 0 && (previous?.activate !== current.activate || previous?.mode !== current.mode || previous?.mixed !== current.mixed)) return;
      current.activate?.();
    },
  };
}

const primaryPress = guardPress(() => primary.value);
const submitPress = guardPress(() => ({ activate: question.value?.submit, mixed: question.value?.mixedSend.value }));
const cancelPress = guardPress(() => ({
  activate: question.value?.requestCancel ?? action.value?.requestConfirmClose,
  mixed: question.value?.mixedSend.value,
}));
const setupActPress = guardPress(() => ({ activate: action.value?.setupHintAct }));
const setupDismissPress = guardPress(() => ({ activate: action.value?.setupHintDismiss }));

function pressPrimary(event: MouseEvent) {
  primaryPress.mousedown();
  if (navigation.value) event.preventDefault();
}
</script>

<template>
  <!-- The setup prompt belongs above the actions, in its own layout row. -->
  <div v-if="action && setupHint" class="setup-hint" data-testid="setup-hint">
    <span class="setup-hint-text">{{ t(`popup.setupHint.${setupHint.id}.text`) }}</span>
    <button class="setup-hint-action" type="button" data-testid="setup-hint-action" v-on="setupActPress">
      {{ t(`popup.setupHint.${setupHint.id}.action`) }}
    </button>
    <button
      class="setup-hint-close"
      type="button"
      data-testid="setup-hint-dismiss"
      :title="t(`popup.setupHint.${setupHint.id}.dismiss`)"
      v-on="setupDismissPress"
    >
      <svg viewBox="0 0 12 12" width="10" height="10" aria-hidden="true">
        <line x1="2" y1="2" x2="10" y2="10" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" />
        <line x1="10" y1="2" x2="2" y2="10" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" />
      </svg>
    </button>
  </div>

  <!-- The visit keeps its footer, action button and label text through promotion. Removing any of them during a
       sidebar update lets WebKit lay out a shorter footer and clamp the reading position before the new one renders. -->
  <div class="footer" :class="{ 'note-footer': note, 'workspace-navigation': workspace && navigation }" data-tauri-drag-region>
    <MemberProvider v-if="member && action" :key="member.id" :contexts="member.contexts">
      <button v-if="!note" class="btn" type="button"
        :disabled="question?.mixedSend.value ? !question.canCancelMixedPage.value : action.submitting.value"
        :data-page-cancel-trigger="question?.mixedSend.value ? '' : undefined"
        @mousedown.left="cancelPress.mousedown(); question?.mixedSend.value && $event.preventDefault()"
        @click="cancelPress.click">
        {{ t("common.cancel") }} <kbd v-if="action.cancelKeyHint" class="sc">{{ cancelShortcut }}</kbd>
      </button>
      <PopupLaterButton :busy="question?.mixedPageSending.value" />
      <span class="spacer"></span>
      <QuickReplyMenu v-if="question" />
      <PageAnnotationChip v-if="note?.group || question?.mixedSend.value" />
      <AnnotationChip v-else-if="note || question" />
      <button v-if="note?.kind === 'unavailable' && !note.group" class="btn" type="button" @click="action.clearUnavailableReply">
        {{ t("popup.note.clear") }}
      </button>
      <button v-if="question && navigation" class="btn nav-previous" type="button"
        :aria-label="workspace ? t('popup.workspace.previousQuestion') : undefined"
        :title="workspace ? t('popup.workspace.previousQuestion') : undefined"
        :disabled="question.submitting.value || !question.canGoPrev.value" @mousedown.prevent @click="question.goPrev">
        <svg v-if="workspace" viewBox="0 0 16 16" aria-hidden="true"><path d="m3.5 10 4.5-4.5 4.5 4.5"/></svg>
        <template v-else>{{ t("popup.prev") }}<kbd v-if="question.canGoPrev.value" class="sc">{{ previousShortcut }}</kbd></template>
      </button>
    </MemberProvider>
    <span v-else class="spacer"></span>
    <button class="btn nav-primary" :class="primary.classes" type="button" :disabled="primary.disabled"
      :aria-label="workspace && navigation ? primary.label : undefined" :title="workspace && navigation ? primary.label : undefined"
      @mousedown="pressPrimary" @click="primaryPress.click">
      <template v-if="workspace && navigation">
        <svg viewBox="0 0 16 16" aria-hidden="true"><path d="m3.5 6 4.5 4.5L12.5 6"/></svg>
      </template>
      <template v-else>
        <svg v-if="note?.kind === 'received'" class="note-check" viewBox="0 0 24 24" aria-hidden="true">
          <path d="m5 12.5 4.5 4.5L19 7" />
        </svg>{{ (note ? " " : "") + primary.label + (action ? " " : "") }}<kbd
          v-if="action?.isConfirm.value || primary.key" class="sc">{{ primary.key }}</kbd>
      </template>
    </button>
    <template v-if="question && navigation && (question.verticalMode.value ? question.lastSeen.value : question.allViewed.value)">
      <button v-if="unanswered.length" class="nav-unanswered" type="button"
        :title="unansweredHint" :aria-label="unansweredHint"
        :data-compact="t('popup.unansweredShort', { n: unanswered.length })"
        :disabled="question.submitting.value || question.mixedPageSending.value"
        @mousedown.prevent @click="question.goToQuestion(unanswered[0])">
        <span>{{ t("popup.unanswered", { n: unanswered.length }) }}</span>
      </button>
      <button class="btn nav-submit" :class="{ 'btn-primary': question.submitPrimary.value }" type="button"
        :disabled="question.mixedSend.value ? !question.canSendMixedPage.value : question.submitting.value || !question.canSubmit.value"
        v-on="submitPress">
        {{ sendingLabel ?? t("common.submit") }}
        <kbd v-if="question.mixedSend.value ? mixedKeyShown : question.submitShowsCmdEnter.value" class="sc">{{ question.submitKeyLabel.value }}</kbd>
      </button>
    </template>
    <span v-else-if="workspace && question && navigation" class="nav-progress">
      {{ t("popup.workspace.progress", { n: question.total.value - unanswered.length, total: question.total.value }) }}
    </span>
    <NoteWakeConfirm v-if="note && member" :key="`wake:${member.id}`" :busy="note.busy" :wake-open="note.wakeOpen" :active="note.active"
      @dismiss-wake="note.dismissWake" @confirm-wake="note.confirmWake" />
  </div>
</template>
