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
import { useInterjectAttachments } from "../interject/useInterjectAttachments";
import { primaryModifierPressed, primaryShortcutLabel } from "../../lib/platform";

const { t } = useI18n();
const submitShortcut = primaryShortcutLabel("enter");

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
  /** Local append resolves on acceptance and rejects on failure so the draft stays intact. */
  localSend?: (
    text: string,
    filePaths: string[],
    pastedImages: ImageAttachment[],
  ) => Promise<AgentMessageReceipt | void>;
  /** Remote Mac interject handler that resolves only after Origin's interject.ack arrives. */
  remoteSend?: (
    text: string,
    filePaths: string[],
    pastedImages: ImageAttachment[],
  ) => Promise<{ ok: boolean; error?: string }>;
}>();

const emit = defineEmits<{
  send: [text: string, filePaths: string[], pastedImages: ImageAttachment[]];
  revoke: [];
  newTask: [projectPath: string];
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

const draft = ref(props.savedDraft ?? "");
const attachments = useInterjectAttachments();
let unlistenDrop: UnlistenFn | null = null;
const busy = ref(false);
const error = ref("");
const receipt = ref<ReceiptNotice | null>(null);
const receiptText = computed(() => {
  const current = receipt.value;
  if (!current) return "";
  return current.key === "console.macs.interjectSent"
    ? t(current.key, { mac: current.mac })
    : t(current.key);
});
const pending = ref<{op: "send"; sessionId: string; text: string; files: string[]; id: string} | null>(null);
// A message sent through an available native channel while the session is not working. Its id, text and files are fixed
// when the first attempt starts, so pressing Send again after a lost answer is the same operation;
// `unknown` marks a verdict that says it may have been sent, which only the user can settle.
const direct = ref<{id: string; kind: AgentKind; sessionId: string; text: string; files: string[]; unknown: boolean} | null>(null);
let stopId: string | null = null;
function editable() { return !busy.value && !pending.value && !direct.value; }
function paste(event: ClipboardEvent) { if (editable()) attachments.onPaste(event); }


// 切换会话时恢复对应会话的未发草稿（离线对端切换不丢草稿）。
watch(
  () => recordSelectionKey(props.record),
  () => {
    draft.value = props.savedDraft ?? "";
    attachments.reset();
    busy.value = false;
    pending.value = null;
    direct.value = null;
    stopId = null;
    error.value = "";
    receipt.value = null;
  }
);
watch(
  () => props.pendingCount,
  (count, prev) => {
    if (count === 0 && (prev ?? 0) > 0 && receipt.value?.key === "console.receiptHookQueued") {
      receipt.value = null;
    }
  },
);
watch(draft, (value) => {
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
  if (!isRemote() && (!!direct.value || !!pending.value)) return true;
  return interjectAllowed();
}

function hasUnsentDraft(): boolean {
  return draft.value.trim().length > 0 || attachments.hasAttachments.value;
}

function showComposer(): boolean {
  if (canSend()) return true;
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
    !direct.value
  ) {
    return t("console.composerPlaceholder");
  }
  return t("console.messagePlaceholder");
}

function deliveryReceipt(delivery: AgentDeliveryOutcome | undefined): ReceiptNotice | null {
  if (delivery?.status === "hookQueued") return { key: "console.receiptHookQueued" };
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

function revokePending(): void {
  if (receipt.value?.key === "console.receiptHookQueued") {
    receipt.value = null;
  }
  emit("revoke");
}

async function sendDirect(text: string): Promise<void> {
  const sessionId = props.record.sessionId;
  busy.value = true;
  error.value = "";
  receipt.value = null;
  try {
    direct.value ??= {
      id: crypto.randomUUID(), kind: props.record.kind, sessionId, text, unknown: false,
      files: await codexDesktopAttachments(attachments.filePaths.value, attachments.pastedImages.value),
    };
    const sent = direct.value;
    const result = await agentsMessage(sent.id, sent.kind, sent.sessionId, sent.text, sent.files);
    // The console may have moved to another session while the answer was on its way.
    if (props.record.sessionId !== sessionId) return;
    if (result.status === "accepted") {
      direct.value = null;
      draft.value = "";
      attachments.reset();
      receipt.value = deliveryReceipt(result.delivery) ?? { key: "console.messageSent" };
    } else if (result.status === "rejected") {
      // Nothing was sent and the id is spent: the draft stays for another try under a new id.
      direct.value = null;
      error.value = result.message;
    } else {
      sent.unknown = true;
      error.value = result.message;
    }
  } catch (e) {
    // No verdict arrived: pressing Send again retries the very same operation.
    if (props.record.sessionId === sessionId) error.value = String(e);
  } finally {
    busy.value = false;
  }
}

async function send(): Promise<void> {
  const text = draft.value.trim();
  if (busy.value || attachments.busy.value || (!text && !attachments.hasAttachments.value) || !canSend()) return;
  if (isRemote() && props.remoteSend) {
    const key = recordSelectionKey(props.record);
    busy.value = true;
    error.value = "";
    receipt.value = null;
    try {
      const result = await props.remoteSend(text, [...attachments.filePaths.value], [...attachments.pastedImages.value]);
      if (recordSelectionKey(props.record) !== key) return;
      if (result.ok) {
        draft.value = "";
        attachments.reset();
        receipt.value = {
          key: "console.macs.interjectSent",
          mac: props.record.hostName || props.record.hostId || "",
        };
      } else {
        error.value = t("console.macs.interjectFailed", {
          mac: props.record.hostName || props.record.hostId,
          reason: result.error || "unknown error",
        });
      }
    } catch (e) {
      if (recordSelectionKey(props.record) === key) {
        error.value = t("console.macs.interjectFailed", {
          mac: props.record.hostName || props.record.hostId,
          reason: String(e),
        });
      }
    } finally {
      busy.value = false;
    }
    return;
  }
  if (direct.value?.unknown) return;
  if (props.record.canMessage || direct.value) {
    await sendDirect(direct.value?.text ?? text);
    return;
  }
  if (
    !props.record.desktop ||
    (!props.record.desktop.connected &&
      (props.record.canInterject ? interjectAllowed() : props.record.state === "working") &&
      !pending.value)
  ) {
    if (!props.localSend) {
      emit("send", text, attachments.filePaths.value, attachments.pastedImages.value);
    } else {
      const key = recordSelectionKey(props.record);
      const filePaths = [...attachments.filePaths.value];
      const pastedImages = [...attachments.pastedImages.value];
      busy.value = true;
      error.value = "";
      receipt.value = null;
      try {
        const result = await props.localSend(text, filePaths, pastedImages);
        if (recordSelectionKey(props.record) !== key) return;
        receipt.value = deliveryReceipt(result?.delivery);
      } catch (e) {
        if (recordSelectionKey(props.record) === key) {
          error.value = e instanceof Error ? e.message : String(e);
        }
        return;
      } finally {
        if (recordSelectionKey(props.record) === key) busy.value = false;
      }
    }
    draft.value = "";
    attachments.reset();
    return;
  }
  if (!props.record.desktop.connected) {
    error.value = t("desktop.reconnect");
    return;
  }
  busy.value = true;
  error.value = "";
  receipt.value = null;
  try {
    if (!pending.value) pending.value = {
      op: "send", sessionId: props.record.sessionId, text,
      files: await codexDesktopAttachments(attachments.filePaths.value, attachments.pastedImages.value),
      id: crypto.randomUUID(),
    };
    await codexDesktop(pending.value);
    pending.value = null;
    draft.value = "";
    attachments.reset();
    receipt.value = { key: "desktop.accepted" };
  } catch (e) {
    error.value = String(e);
  } finally {
    busy.value = false;
  }
}
async function stop() {
  if (busy.value) return;
  if (!props.record.desktop?.canInterrupt) { error.value = t("desktop.reconnect"); return; }
  busy.value = true;
  error.value = "";
  try {
    stopId ??= crypto.randomUUID();
    await codexDesktop({ op: "stop", sessionId: props.record.sessionId, id: stopId });
    stopId = null;
    receipt.value = { key: "desktop.accepted" };
  } catch (e) { error.value = String(e); }
  finally { busy.value = false; }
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
      <button class="pending-revoke" type="button" @click="revokePending">{{ t("console.revoke") }}</button>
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
            v-model="draft"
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
            <button v-if="record.desktop?.canInterrupt && record.state === 'working'" class="ws-btn" type="button" :disabled="busy" @click="stop">{{ t('desktop.stop') }}</button>
            <button
              class="ws-btn primary send"
              type="button"
              :disabled="!canSend() || (!draft.trim() && !attachments.hasAttachments.value) || attachments.busy.value || busy || direct?.unknown"
              @click="send"
            >
              {{ t("console.send") }} <span class="kbd">{{ submitBareEnter ? "↵" : submitShortcut }}</span>
            </button>
          </div>
        </div>
        <p v-if="attachments.error.value" class="attachment-error" role="alert">
          {{ attachments.error.value }}
        </p>
        <p v-if="error" class="attachment-error" role="alert">{{ error }}</p>
        <p v-else-if="receiptText" class="interact-hint" role="status">{{ receiptText }}</p>
        <button v-if="(pending || direct) && !busy" class="pending-revoke" type="button" @click="pending = null; direct = null; error = ''">{{ t('desktop.checked') }}</button>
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
      <p v-if="error" class="attachment-error" role="alert">{{ error }}</p>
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
