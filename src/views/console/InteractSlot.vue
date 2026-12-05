<script setup lang="ts">
// The daemon advertises native continuation for idle and ended sessions through canMessage.
// Working sessions use their existing native or tool-hook message channel.
import { agentsMessage, codexDesktop, codexDesktopAttachments } from "../../lib/ipc";
import { onBeforeUnmount, onMounted, ref, watch } from "vue";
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

const draft = ref(props.savedDraft ?? "");
const attachments = useInterjectAttachments();
let unlistenDrop: UnlistenFn | null = null;
const busy = ref(false);
const error = ref("");
const receipt = ref("");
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
    pending.value = null;
    direct.value = null;
    stopId = null;
    error.value = "";
    receipt.value = "";
  }
);
watch(draft, (value) => {
  emit("update:draft", recordSelectionKey(props.record), value);
});

function isRemote(): boolean {
  return !!props.record.hostId && props.record.hostId !== "local";
}

function remoteInterjectAllowed(): boolean {
  if (props.record.canInterject) {
    return props.record.canInterject.ok ?? props.record.canInterject.allowed ?? false;
  }
  return props.record.state === "working" && props.record.kind !== "grok";
}

function canSend(): boolean {
  if (isRemote()) {
    if (props.hostOnline === false) return false;
    return remoteInterjectAllowed();
  }
  return (
    !!props.record.desktop || !!props.record.canMessage || !!direct.value ||
    (props.record.state === "working" && props.record.kind !== "grok")
  );
}

function showComposer(): boolean {
  if (canSend()) return true;
  return (
    isRemote() &&
    props.hostOnline === false &&
    (draft.value.trim().length > 0 || remoteInterjectAllowed())
  );
}
function placeholder(): string {
  if (props.record.desktop?.connected) return t("desktop.message");
  return t(props.record.canMessage || direct.value ? "console.messagePlaceholder" : "console.composerPlaceholder");
}

async function sendDirect(text: string): Promise<void> {
  const sessionId = props.record.sessionId;
  busy.value = true;
  error.value = "";
  receipt.value = "";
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
      receipt.value = t("console.messageSent");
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
    receipt.value = "";
    try {
      const result = await props.remoteSend(text, [...attachments.filePaths.value], [...attachments.pastedImages.value]);
      if (recordSelectionKey(props.record) !== key) return;
      if (result.ok) {
        draft.value = "";
        attachments.reset();
        receipt.value = t("console.macs.interjectSent", { mac: props.record.hostName || props.record.hostId });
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
  if (!props.record.desktop || (!props.record.desktop.connected && props.record.state === "working" && !pending.value)) {
    emit("send", text, attachments.filePaths.value, attachments.pastedImages.value);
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
  receipt.value = "";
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
    receipt.value = t("desktop.accepted");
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
    receipt.value = t("desktop.accepted");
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
    <template v-if="showComposer()">
      <p v-if="isRemote() && hostOnline === false" class="interact-hint" role="status" data-testid="remote-offline-hint">
        {{ t("console.macs.offlineNoWrite", { mac: record.hostName || record.hostId }) }}
      </p>
      <div v-if="!record.desktop?.connected && pendingCount > 0" class="ij-pending">
        <span class="pending-badge">{{ t("console.pendingCount", { n: pendingCount }) }}</span>
        <span v-if="pendingAttachmentCount" class="pending-attachments">
          {{ t("console.pendingAttachments", { n: pendingAttachmentCount }) }}
        </span>
        <span class="pending-text" :title="pendingText">{{ pendingText }}</span>
        <button class="pending-revoke" @click="emit('revoke')">{{ t("console.revoke") }}</button>
      </div>
      <div class="composer-stack" data-interject-drop @paste="paste">
        <div class="answer-composer message-composer">
          <div class="input-wrap">
            <textarea
              v-model="draft"
              class="textarea"
              rows="2"
              :placeholder="placeholder()"
              :readonly="!editable()"
              @keydown="onKeydown"
            />
            <button
              class="img-btn"
              type="button"
              :title="t('interject.addAttachment')"
              :aria-label="t('interject.addAttachment')"
              :disabled="attachments.busy.value || !editable()"
              @mousedown.prevent
              @click="attachments.chooseFiles"
            >
              <svg
                viewBox="0 0 24 24"
                fill="none"
                stroke="currentColor"
                stroke-width="1.7"
                stroke-linecap="round"
                stroke-linejoin="round"
                aria-hidden="true"
              >
                <rect x="3" y="3" width="18" height="18" rx="2" />
                <circle cx="8.5" cy="8.5" r="1.6" />
                <path d="M21 15l-5-5L5 21" />
              </svg>
            </button>
          </div>
          <ComposerAttachments
            :images="attachments.composerImages.value"
            :files="attachments.composerFiles.value"
            @image-error="attachments.onComposerImageError"
            @remove-image="(index) => editable() && attachments.removeComposerImage(index)"
            @remove-file="(index) => editable() && attachments.removeComposerFile(index)"
          />
          <div class="composer-actions">
            <button v-if="record.desktop?.canInterrupt && record.state === 'working'" class="btn" :disabled="busy" @click="stop">{{ t('desktop.stop') }}</button>
            <button
              class="btn primary send"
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
        <p v-else-if="receipt" class="interact-hint" role="status">{{ receipt }}</p>
        <button v-if="(pending || direct) && !busy" class="pending-revoke" @click="pending = null; direct = null; error = ''">{{ t('desktop.checked') }}</button>
      </div>
    </template>
    <p v-else-if="record.state === 'working' && record.kind === 'grok'" class="interact-hint">
      {{ t("console.grokHint") }}
    </p>
    <p v-else-if="record.state === 'idle'" class="interact-hint">
      {{ t("console.idleHint") }}
      <template v-if="newTaskSupported && record.cwd">
        ·
        <a href="#" @click.prevent="emit('newTask', record.cwd!)">{{ t("console.newTask") }}</a>
      </template>
    </p>
    <p v-else class="interact-hint">{{ t("console.endedHint") }}</p>
  </div>
</template>

<style scoped>
.interact {
  flex: 0 0 auto;
  padding: 10px 16px 12px;
  border-top: var(--hairline) solid var(--border);
}
.ij-pending {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 5px 9px;
  margin-bottom: 8px;
  border-radius: 7px;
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
  background: color-mix(in srgb, var(--text-primary) 10%, transparent);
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
.message-composer {
  gap: 12px;
}
.message-composer .input-wrap {
  flex: 1 1 auto;
}
.message-composer .textarea {
  min-height: 64px;
  max-height: 120px;
}
.composer-actions {
  display: flex;
  gap: 8px;
  justify-content: flex-end;
}
.attachment-error {
  margin: 0;
  color: var(--danger, #d70015);
  font-size: 11px;
}
.btn {
  appearance: none;
  border: var(--hairline) solid var(--control-border);
  background: var(--control-bg);
  box-shadow: var(--clickable-shadow);
  color: var(--text-primary);
  font-size: 12.5px;
  font-weight: 600;
  padding: 5px 14px;
  border-radius: 7px;
  cursor: pointer;
}
.btn:disabled {
  opacity: 0.45;
  cursor: default;
}
.btn.primary {
  border-color: transparent;
  background: var(--accent);
  color: #fff;
}
.btn.primary:hover:not(:disabled) {
  background: #0071e3;
}
.btn.send {
  flex: 0 0 auto;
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
