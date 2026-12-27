<script setup lang="ts">
// The daemon selects the delivery channel for both direct messages and working-session appends.
import {
  type AgentDeliveryOutcome,
  type AgentMessageReceipt,
  agentsMessage,
  codexDesktop,
  codexDesktopAttachments,
} from "../../lib/ipc";
import { computed, onBeforeUnmount, onMounted, ref, watch } from "vue";
import { useI18n } from "vue-i18n";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import type { UnlistenFn } from "@tauri-apps/api/event";
import type { AgentKind, AgentRecord, ImageAttachment } from "../../lib/types";
import { recordSelectionKey } from "../../lib/desktopV7";
import ComposerAttachments from "../../components/ComposerAttachments.vue";
import { useInterjectAttachments, type AttachmentDraft } from "../interject/useInterjectAttachments";
import { primaryModifierPressed, primaryShortcutLabel } from "../../lib/platform";

const { t } = useI18n();
const submitShortcut = primaryShortcutLabel("enter");

export interface RemoteSendResult {
  ok: boolean;
  error?: string;
  unresolved?: boolean;
  retryable?: boolean;
}

const props = defineProps<{
  record: AgentRecord;
  /** 裸 Enter 发送（popupSubmitKey=enter）；否则 ⌘/Ctrl+Enter。 */
  submitBareEnter: boolean;
  /** 待送达全文（interject_peek；空=无待送达）。 */
  pendingText: string;
  pendingCount: number;
  pendingAttachmentCount: number;
  newTaskSupported: boolean;
  /** False when the remote Mac owning this session is offline (keeps draft, disables send). */
  hostOnline?: boolean;
  /** Optional externally-preserved draft text (e.g. unsent draft when switching sessions). */
  savedDraft?: string;
  savedSendState?: ComposerSendState;
  revokeDisabled?: boolean;
  localSend?: (
    text: string,
    filePaths: string[],
    pastedImages: ImageAttachment[],
    operationId?: string,
  ) => Promise<AgentMessageReceipt | void>;
  /** Remote Mac interject handler that resolves only after Origin's interject.ack arrives. */
  remoteSend?: (
    text: string,
    filePaths: string[],
    pastedImages: ImageAttachment[],
  ) => Promise<RemoteSendResult>;
}>();

const emit = defineEmits<{
  send: [text: string, filePaths: string[], pastedImages: ImageAttachment[]];
  revoke: [];
  clearRemoteReview: [key: string];
  newTask: [projectPath: string];
  "update:sendState": [key: string, state: ComposerSendState | null];
  "update:draft": [key: string, text: string];
}>();

type ReceiptNotice =
  | {
      key:
        | "console.receiptHookQueued"
        | "console.receiptTerminalSent"
        | "console.receiptNativeDelivered"
        | "console.receiptNativeQueued"
        | "console.messageSent"
        | "desktop.accepted";
    }
  | { key: "console.macs.interjectSent"; mac: string };

export interface ComposerSendState {
  draft: string;
  attachments: AttachmentDraft;
  busy: boolean;
  error: string;
  pending: { op: "send"; sessionId: string; text: string; files: string[]; id: string } | null;
  direct: { id: string; kind: AgentKind; sessionId: string; text: string; files: string[]; unknown: boolean } | null;
  localPending: { id: string; text: string; filePaths: string[]; unknown: boolean } | null;
  remoteUnknown: boolean;
  remoteRetryable?: boolean;
}

function initialState(): ComposerSendState {
  return props.savedSendState ?? {
    draft: props.savedDraft ?? "",
    attachments: { paths: [], pasted: [], pastedSequence: 0 },
    busy: false, error: "", pending: null, direct: null, localPending: null, remoteUnknown: false,
  };
}

// Keep the same reactive object across remounts so late replies settle the original session.
const state = ref(initialState());
const attachments = useInterjectAttachments(computed(() => state.value.attachments));
let unlistenDrop: UnlistenFn | null = null;
const receipt = ref<ReceiptNotice | null>(null);
const receiptText = computed(() => {
  const current = receipt.value;
  if (!current) return "";
  return current.key === "console.macs.interjectSent"
    ? t(current.key, { mac: current.mac })
    : t(current.key);
});
const hasPendingSend = computed(() => {
  const { pending, direct, localPending, remoteUnknown } = state.value;
  return !!(pending || direct || localPending || remoteUnknown);
});
// An acknowledgement timeout permits resending the locked draft under its original operation ID.
const needsReview = computed(() =>
  (state.value.remoteUnknown && !state.value.remoteRetryable) ||
  state.value.localPending?.unknown || state.value.direct?.unknown,
);
let stopId: string | null = null;

function clearReview(key: string) {
  const current = state.value;
  if (current.remoteUnknown) emit("clearRemoteReview", key);
  current.pending = null;
  current.direct = null;
  current.localPending = null;
  current.remoteUnknown = false;
  current.remoteRetryable = false;
  current.error = "";
}

function editable() {
  return !state.value.busy && !hasPendingSend.value;
}
function paste(event: ClipboardEvent) { if (editable()) attachments.onPaste(event); }

watch(
  () => recordSelectionKey(props.record),
  () => {
    state.value = initialState();
    stopId = null;
    receipt.value = null;
  }
);
watch(() => props.savedSendState, saved => {
  if (saved && saved !== state.value) state.value = saved;
});
watch(
  () => {
    const current = state.value;
    return current.draft || attachments.hasAttachments.value || current.busy || current.error || hasPendingSend.value
      ? current : null;
  },
  current => emit("update:sendState", recordSelectionKey(props.record), current),
);
watch(
  () => props.pendingCount,
  (count, prev) => {
    if (count === 0 && (prev ?? 0) > 0 && receipt.value?.key === "console.receiptHookQueued") {
      receipt.value = null;
    }
  },
);
watch(() => state.value.draft, (value) => {
  emit("update:draft", recordSelectionKey(props.record), value);
});

function isRemote(): boolean {
  return !!props.record.hostId && props.record.hostId !== "local";
}

function interjectAllowed(): boolean {
  if (props.record.canInterject) {
    return props.record.canInterject.ok ?? props.record.canInterject.allowed ?? false;
  }
  if (isRemote()) {
    return props.record.state === "working";
  }
  return !!props.record.desktop || !!props.record.canMessage || props.record.state === "working";
}

function canSend(): boolean {
  if (isRemote() && props.hostOnline === false) return false;
  if (!isRemote() && (!!state.value.direct || !!state.value.pending || !!state.value.localPending)) return true;
  return interjectAllowed();
}

function hasUnsentDraft(): boolean {
  return state.value.draft.trim().length > 0 || attachments.hasAttachments.value;
}

function showComposer(): boolean {
  if (canSend() || hasPendingSend.value) return true;
  if (hasUnsentDraft()) return true;
  return isRemote() && props.hostOnline === false && interjectAllowed();
}

function unavailableHint(): string {
  const reason = props.record.canInterject?.reason;
  if (reason === "desktopDisconnected") return t("console.desktopDisconnectedHint");
  if (reason === "controlStarting") return t("console.controlStartingHint");
  return props.record.state === "idle" ? t("console.idleHint") : t("console.endedHint");
}

function placeholder(): string {
  if (props.record.desktop?.connected) return t("desktop.message");
  // Working Cursor sessions route only through the preToolUse hook; other agents use the
  // unified multi-tier router (native, terminal, lossless hook, or hook deny).
  if (
    props.record.state === "working" &&
    props.record.kind === "cursor" &&
    !props.record.canMessage &&
    !state.value.direct
  ) {
    return t("console.composerPlaceholder");
  }
  return t("console.messagePlaceholder");
}

function deliveryReceipt(delivery: AgentDeliveryOutcome | undefined): ReceiptNotice | null {
  if (delivery?.status === "hookQueued") {
    return delivery.pending > 0 ? { key: "console.receiptHookQueued" } : null;
  }
  if (delivery?.status === "delivered" || delivery?.status === "nativeQueued") {
    if (delivery.tier === "rexTerminal") return { key: "console.receiptTerminalSent" };
    if (delivery.tier === "nativeProtocol") {
      return {
        key:
          delivery.status === "delivered"
            ? "console.receiptNativeDelivered"
            : "console.receiptNativeQueued",
      };
    }
  }
  return null;
}

const canRevoke = computed(() => editable() && !props.revokeDisabled);

function revokePending(): void {
  if (!canRevoke.value) return;
  if (receipt.value?.key === "console.receiptHookQueued") {
    receipt.value = null;
  }
  emit("revoke");
}

async function send(): Promise<void> {
  const current = state.value;
  const text = current.draft.trim();
  if (needsReview.value || current.busy || attachments.busy.value || (!text && !attachments.hasAttachments.value) || !canSend()) return;
  const { record, localSend, remoteSend } = props;
  const paths = [...attachments.filePaths.value];
  const images = [...attachments.pastedImages.value];
  current.busy = true;
  current.error = "";
  receipt.value = null;
  let notice: ReceiptNotice | null = null;
  const remote = isRemote() && remoteSend;
  const useAppend = !record.desktop ||
    (!record.desktop.connected && (record.canInterject ? interjectAllowed() : record.state === "working"));
  try {
    if (remote) {
      const result = await remote(text, paths, images);
      current.remoteUnknown = !!result.unresolved;
      current.remoteRetryable = !!result.retryable;
      if (!result.ok) {
        current.error = t("console.macs.interjectFailed", {
          mac: record.hostName || record.hostId,
          reason: result.error || "unknown error",
        });
        return;
      }
      notice = { key: "console.macs.interjectSent", mac: record.hostName || record.hostId || "" };
    } else if (current.direct || (!current.localPending && !current.pending && record.canMessage)) {
      current.direct ??= {
        id: crypto.randomUUID(), kind: record.kind, sessionId: record.sessionId, text, unknown: false,
        files: await codexDesktopAttachments(paths, images),
      };
      const sent = current.direct;
      const result = await agentsMessage(sent.id, sent.kind, sent.sessionId, sent.text, sent.files);
      if (result.status !== "accepted") {
        if (result.status === "rejected") current.direct = null;
        else sent.unknown = true;
        current.error = result.message;
        return;
      }
      current.direct = null;
      notice = deliveryReceipt(result.delivery) ?? { key: "console.messageSent" };
    } else if (current.localPending || (!current.pending && useAppend)) {
      if (!localSend) {
        emit("send", text, paths, images);
      } else {
        current.localPending ??= {
          id: crypto.randomUUID(), text, unknown: false,
          filePaths: images.length ? await codexDesktopAttachments(paths, images) : paths,
        };
        const sent = current.localPending;
        const result = await localSend(sent.text, sent.filePaths, [], sent.id);
        if (result && result.status !== "accepted") {
          if (result.status === "rejected") {
            current.localPending = null;
            current.error = result.message || result.reason || "";
          } else {
            sent.unknown = true;
            current.error = result.message || "";
          }
          return;
        }
        current.localPending = null;
        notice = deliveryReceipt(result?.delivery);
        if (notice?.key === "console.receiptHookQueued" && props.pendingCount === 0) notice = null;
      }
    } else {
      if (!record.desktop?.connected) {
        current.error = t("desktop.reconnect");
        return;
      }
      current.pending ??= {
        op: "send", sessionId: record.sessionId, text,
        files: await codexDesktopAttachments(paths, images),
        id: crypto.randomUUID(),
      };
      await codexDesktop(current.pending);
      current.pending = null;
      notice = { key: "desktop.accepted" };
    }
    current.draft = "";
    if (current === state.value) {
      attachments.reset();
      receipt.value = notice;
    }
  } catch (e) {
    current.error = remote
      ? t("console.macs.interjectFailed", { mac: record.hostName || record.hostId, reason: String(e) })
      : e instanceof Error ? e.message : String(e);
  } finally {
    current.busy = false;
  }
}
async function stop() {
  if (state.value.busy) return;
  if (!props.record.desktop?.canInterrupt) { state.value.error = t("desktop.reconnect"); return; }
  state.value.busy = true;
  state.value.error = "";
  try {
    stopId ??= crypto.randomUUID();
    await codexDesktop({ op: "stop", sessionId: props.record.sessionId, id: stopId });
    stopId = null;
    receipt.value = { key: "desktop.accepted" };
  } catch (e) { state.value.error = String(e); }
  finally { state.value.busy = false; }
}

function onKeydown(e: KeyboardEvent): void {
  if (e.key !== "Enter" || e.isComposing || e.keyCode === 229) return;
  const withModifier = primaryModifierPressed(e);
  if (props.submitBareEnter) {
    // enter 模式：裸 Enter 发送，任意修饰键换行。
    if (!e.metaKey && !e.ctrlKey && !e.shiftKey && !e.altKey) {
      e.preventDefault();
      send();
    }
  } else if (withModifier && !e.shiftKey && !e.altKey) {
    e.preventDefault();
    send();
  }
}

function isComposerDrop(x: number, y: number): boolean {
  const dpr = window.devicePixelRatio || 1;
  for (const [cx, cy] of [
    [x, y],
    [x / dpr, y / dpr],
  ]) {
    if (document.elementFromPoint(cx, cy)?.closest("[data-interject-drop]")) return true;
  }
  return false;
}

onMounted(async () => {
  unlistenDrop = await getCurrentWebview().onDragDropEvent((event) => {
    if (
      event.payload.type === "drop" &&
      canSend() && editable() &&
      isComposerDrop(event.payload.position.x, event.payload.position.y)
    ) {
      attachments.appendPaths(event.payload.paths);
    }
  });
});

onBeforeUnmount(() => unlistenDrop?.());
</script>

<template>
  <div class="interact">
    <div v-if="pendingCount > 0" class="ij-pending">
      <span class="pending-badge">{{ t("console.pendingCount", { n: pendingCount }) }}</span>
      <span v-if="pendingAttachmentCount" class="pending-attachments">
        {{ t("console.pendingAttachments", { n: pendingAttachmentCount }) }}
      </span>
      <span class="pending-text" :title="pendingText">{{ pendingText }}</span>
      <button class="pending-revoke" type="button" :disabled="!canRevoke" @click="revokePending">{{ t("console.revoke") }}</button>
    </div>
    <template v-if="showComposer()">
      <p v-if="isRemote() && hostOnline === false" class="interact-hint" role="status" data-testid="remote-offline-hint">
        {{ t("console.macs.offlineNoWrite", { mac: record.hostName || record.hostId }) }}
      </p>
      <p v-else-if="!canSend()" class="interact-hint" role="status">
        {{ unavailableHint() }}
      </p>
      <div class="composer-stack" data-interject-drop @paste="paste">
        <div class="composer">
          <textarea
            v-model="state.draft"
            class="composer-input"
            rows="2"
            :placeholder="placeholder()"
            :readonly="!editable()"
            @keydown="onKeydown"
          />
          <ComposerAttachments
            :images="attachments.composerImages.value"
            :files="attachments.composerFiles.value"
            @image-error="attachments.onComposerImageError"
            @remove-image="(index) => editable() && attachments.removeComposerImage(index)"
            @remove-file="(index) => editable() && attachments.removeComposerFile(index)"
          />
          <div class="composer-bar">
            <button
              class="ws-icon-btn composer-attach"
              type="button"
              :title="t('interject.addAttachment')"
              :aria-label="t('interject.addAttachment')"
              :disabled="attachments.busy.value || !editable()"
              @mousedown.prevent
              @click="attachments.chooseFiles"
            >
              <svg viewBox="0 0 24 24" aria-hidden="true"><path d="m21 11.5-8.6 8.6a5.5 5.5 0 0 1-7.8-7.8l8.6-8.6a3.7 3.7 0 0 1 5.2 5.2l-8.7 8.6a1.8 1.8 0 0 1-2.6-2.6l8-8" /></svg>
            </button>
            <span class="spacer" />
            <button v-if="record.desktop?.canInterrupt && record.state === 'working'" class="ws-btn" type="button" :disabled="state.busy" @click="stop">{{ t('desktop.stop') }}</button>
            <button
              class="ws-btn primary send"
              type="button"
              :disabled="!canSend() || (!state.draft.trim() && !attachments.hasAttachments.value) || attachments.busy.value || state.busy || needsReview"
              @click="send"
            >
              {{ t("console.send") }} <span class="kbd">{{ submitBareEnter ? "↵" : submitShortcut }}</span>
            </button>
          </div>
        </div>
        <p v-if="attachments.error.value" class="attachment-error" role="alert">
          {{ attachments.error.value }}
        </p>
        <p v-if="state.error" class="attachment-error" role="alert">{{ state.error }}</p>
        <p v-else-if="receiptText" class="interact-hint" role="status">{{ receiptText }}</p>
        <button v-if="hasPendingSend && !state.busy" class="pending-revoke" type="button" @click="clearReview(recordSelectionKey(record))">{{ t('desktop.checked') }}</button>
      </div>
    </template>
    <template v-else>
      <p class="interact-hint">
        {{ unavailableHint() }}
        <template v-if="record.state === 'idle' && newTaskSupported && record.cwd && record.canInterject?.reason !== 'controlStarting'">
          ·
          <a href="#" @click.prevent="emit('newTask', record.cwd!)">{{ t("console.newTask") }}</a>
        </template>
      </p>
      <p v-if="state.error" class="attachment-error" role="alert">{{ state.error }}</p>
    </template>
  </div>
</template>

<style scoped>
.interact {
  flex: 0 0 auto;
  padding: 10px var(--ws-gutter) 14px;
  background: var(--ws-paper);
}
.ij-pending {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 6px 10px;
  margin-bottom: 8px;
  border-radius: var(--ws-radius);
  background: color-mix(in srgb, var(--accent) 10%, transparent);
  font-size: 12px;
}
.pending-badge {
  flex: 0 0 auto;
  padding: 1px 8px;
  border-radius: 999px;
  font-size: 10px;
  font-weight: 600;
  background: color-mix(in srgb, var(--accent) 18%, transparent);
  color: var(--accent);
  white-space: nowrap;
}
.pending-text {
  flex: 1 1 auto;
  min-width: 0;
  color: var(--text-secondary);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.pending-attachments {
  flex: 0 0 auto;
  color: var(--text-tertiary);
  font-size: 11px;
  white-space: nowrap;
}
.pending-revoke {
  flex: 0 0 auto;
  border: none;
  background: transparent;
  color: var(--text-secondary);
  font-size: 11px;
  font-weight: 600;
  padding: 2px 6px;
  border-radius: 5px;
  cursor: pointer;
}
.pending-revoke:hover {
  background: var(--ws-hover);
  color: var(--text-primary);
}
.composer-stack {
  display: flex;
  flex-direction: column;
  gap: 7px;
}
.composer-stack :deep(.reply-files) {
  margin-top: 0;
}
/* The message box and its buttons are one field: a card of the same kind as the others of the window. */
.composer {
  display: flex;
  flex-direction: column;
  gap: 4px;
  padding: 8px 8px 6px 12px;
  border: 1px solid transparent;
  border-radius: var(--ws-radius);
  background: var(--ws-group);
  box-shadow: var(--ws-depth);
}
.composer:focus-within {
  background: var(--ws-group);
  border-color: color-mix(in srgb, var(--accent) 70%, transparent);
  box-shadow: 0 0 0 2px color-mix(in srgb, var(--accent) 15%, transparent);
}
.composer-input {
  display: block;
  box-sizing: border-box;
  width: 100%;
  min-height: 44px;
  max-height: 140px;
  padding: 2px 0;
  margin: 0;
  border: 0;
  outline: none;
  resize: none;
  background: transparent;
  color: var(--text-primary);
  font: inherit;
  font-size: 13px;
  line-height: 20px;
}
/* The card around the text shows the focus; the text itself must not draw a second ring inside it. */
.composer-input:focus,
.composer-input:focus-visible {
  box-shadow: none;
}
.composer-input::placeholder {
  color: var(--text-tertiary);
}
.composer-bar {
  display: flex;
  align-items: center;
  gap: 6px;
}
.composer-attach {
  width: 28px;
  height: 28px;
  margin-left: -6px;
}
.composer-attach svg {
  width: 16px;
  height: 16px;
}
.spacer {
  flex: 1 1 auto;
}
.ws-btn.send {
  height: 28px;
  padding: 0 12px;
}
.ws-btn.send:disabled {
  background: color-mix(in srgb, var(--accent) 32%, transparent);
  box-shadow: none;
  opacity: 1;
}
.attachment-error {
  margin: 0;
  color: var(--danger, #d70015);
  font-size: 11px;
}
.kbd {
  font-size: 10.5px;
  opacity: 0.75;
  margin-left: 2px;
}
.interact-hint {
  margin: 2px 0;
  font-size: 12px;
  color: var(--text-tertiary);
}
.interact-hint a {
  color: var(--accent);
  text-decoration: none;
}
</style>
