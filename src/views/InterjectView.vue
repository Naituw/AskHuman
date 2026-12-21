<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref } from "vue";
import { useI18n } from "vue-i18n";
import type { UnlistenFn } from "@tauri-apps/api/event";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import { windowLiveSettings } from "../SecondaryApp.vue";
import { applyTheme } from "../lib/theme";
import { primaryModifierPressed, primaryShortcutLabel } from "../lib/platform";
import { applyLanguage } from "../i18n";
import { interjectCancel, interjectInit, interjectSubmit } from "../lib/ipc";
import { connectDesktopV7, type DesktopV7Client } from "../lib/desktopV7";
import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import type { AgentKind } from "../lib/types";
import ComposerAttachments from "../components/ComposerAttachments.vue";
import BrandBadge from "./setup/BrandBadge.vue";
import { resolveAgentBadgeId } from "./setup/brandBadges";
import { useInterjectAttachments } from "./interject/useInterjectAttachments";

const { t } = useI18n();
const cancelShortcut = primaryShortcutLabel("w");
const submitShortcut = primaryShortcutLabel("enter");

// 目标 agent 信息由 Rust 侧经窗口 URL 注入：?view=interject&session=...&kind=...&project=...&targetHost=...
const params = new URLSearchParams(window.location.search);
const session = params.get("session") ?? "";
const kind = params.get("kind") ?? "";
const project = params.get("project") ?? "";
const targetHost = params.get("targetHost") || "local";
const isRemote = targetHost !== "local";
const remoteAgentKey = kind ? `${kind}:${session}` : session;
const submitError = ref("");
let v7Client: DesktopV7Client | null = null;
let v7Off: (() => void) | null = null;
type InterjectResult = { ok: boolean; error?: string; body?: Record<string, unknown> };
const remoteWaiters = new Map<string, (res: InterjectResult) => void>();
let pendingRemoteRetry: { sig: string; opId: string; files: string[] } | null = null;

const text = ref("");
// 打开时已有待送达条数（>0 时提示「提交将整体覆盖」）。
const pendingEntries = ref(0);
const loaded = ref(false);
const sending = ref(false);
const textarea = ref<HTMLTextAreaElement | null>(null);
const attachments = useInterjectAttachments();

function kindLabel(k: string): string {
  const known: AgentKind[] = ["claude", "codex", "cursor", "grok", "pi", "antigravity", "dsh"];
  return known.includes(k as AgentKind) ? t(`agents.kind.${k}`) : k;
}

// 可提交：有内容，或「清空已有待送达」（预填被删空也算一次有效提交 = 撤回）。
const canSend = computed(
  () =>
    !sending.value &&
    !attachments.busy.value &&
    (text.value.trim().length > 0 || attachments.hasAttachments.value || pendingEntries.value > 0),
);

async function send(): Promise<void> {
  if (!canSend.value) return;
  sending.value = true;
  submitError.value = "";
  if (isRemote) {
    try {
      if (!v7Client) throw new Error("Remote host connection unavailable");
      const trimmed = text.value.trim();
      const hasContent = trimmed.length > 0 || attachments.hasAttachments.value;
      const sig = JSON.stringify({
        trimmed,
        paths: attachments.filePaths.value,
        images: attachments.pastedImages.value.map((img) => [img.filename, img.mediaType, img.data]),
        clear: !hasContent,
        replace: hasContent && pendingEntries.value > 0 && !attachments.hasAttachments.value,
      });
      const files =
        pendingRemoteRetry && pendingRemoteRetry.sig === sig
          ? pendingRemoteRetry.files
          : hasContent && (attachments.filePaths.value.length || attachments.pastedImages.value.length)
          ? await v7Client.uploadFiles(
              targetHost,
              { agentKey: remoteAgentKey },
              attachments.filePaths.value,
              attachments.pastedImages.value,
            )
          : [];
      const opId =
        pendingRemoteRetry && pendingRemoteRetry.sig === sig
          ? pendingRemoteRetry.opId
          : crypto.randomUUID();
      pendingRemoteRetry = { sig, opId, files };
      const operation = !hasContent
        ? { kind: "clear" }
        : pendingEntries.value > 0 && files.length === 0
        ? { kind: "replace", text: trimmed }
        : { kind: "send", text: trimmed, files };
      const res = await new Promise<InterjectResult>((resolve, reject) => {
        const timer = window.setTimeout(() => {
          remoteWaiters.delete(opId);
          reject(new Error("Interject timed out"));
        }, 15_000);
        remoteWaiters.set(opId, (r) => {
          window.clearTimeout(timer);
          resolve(r);
        });
        v7Client!
          .send({ op: "consoleInterject", targetHost, agentKey: remoteAgentKey, opId, operation })
          .catch((err) => {
            window.clearTimeout(timer);
            remoteWaiters.delete(opId);
            reject(err);
          });
      });
      const unresolved =
        res.error === "timeout" ||
        res.error === "controlUnknown" ||
        res.error === "desktopUnknown";
      if (res.ok || !unresolved) pendingRemoteRetry = null;
      if (!res.ok) {
        submitError.value = res.error || "Remote interject rejected";
        sending.value = false;
        return;
      }
      await getCurrentWebviewWindow().close().catch(() => {});
    } catch (err) {
      submitError.value = String(err);
      sending.value = false;
    }
    return;
  }
  try {
    await interjectSubmit(
      session,
      text.value.trim(),
      attachments.filePaths.value,
      attachments.pastedImages.value,
    );
  } catch (err) {
    submitError.value = err instanceof Error ? err.message : String(err);
    sending.value = false;
  }
}

async function cancel(): Promise<void> {
  try {
    if (isRemote) await getCurrentWebviewWindow().close();
    else await interjectCancel(session);
  } catch (err) {
    console.warn("interject cancel failed", err);
  }
}

function onKeydown(e: KeyboardEvent): void {
  if (primaryModifierPressed(e) && e.key === "Enter") {
    e.preventDefault();
    void send();
  } else if (
    e.key === "Escape" ||
    (primaryModifierPressed(e) && e.key.toLowerCase() === "w")
  ) {
    e.preventDefault();
    void cancel();
  }
}

let unlistenDragDrop: UnlistenFn | null = null;
let disposed = false;

onMounted(async () => {
  if (isRemote) {
    if (!windowLiveSettings().themeApplied) {
      const initialTheme = params.get("theme");
      if (initialTheme === "light" || initialTheme === "dark") applyTheme(initialTheme);
    }
    const client = await connectDesktopV7();
    if (disposed) {
      client?.close();
      return;
    }
    if (client) {
      v7Client = client;
      v7Off = client.onEvent((ev) => {
        if (ev.event === "interjectResult" && ev.hostId === targetHost) {
          const w = remoteWaiters.get(ev.opId);
          if (w) {
            remoteWaiters.delete(ev.opId);
            const status = typeof ev.body.status === "string" ? ev.body.status : "ok";
            const ok = status === "queued" || status === "delivered" || status === "ok";
            w({ ok, error: typeof ev.body.reason === "string" ? ev.body.reason : ok ? undefined : status, body: ev.body });
          }
        } else if (ev.event === "operationError" && ev.hostId === targetHost) {
          const w = remoteWaiters.get(ev.opId);
          if (w) {
            remoteWaiters.delete(ev.opId);
            w({ ok: false, error: ev.error });
          }
        }
      });
      const opId = crypto.randomUUID();
      try {
        const res = await new Promise<{ ok: boolean; body?: Record<string, unknown> }>((resolve, reject) => {
          const timer = window.setTimeout(() => { remoteWaiters.delete(opId); reject(new Error("timeout")); }, 10_000);
          remoteWaiters.set(opId, (r) => { window.clearTimeout(timer); resolve(r); });
          client.send({ op: "consoleInterject", targetHost, agentKey: remoteAgentKey, opId, operation: { kind: "query" } })
            .catch((e) => { window.clearTimeout(timer); remoteWaiters.delete(opId); reject(e); });
        });
        if (disposed) return;
        if (res.body) {
          const items = Array.isArray(res.body.items) ? (res.body.items as Array<{ text?: string }>) : [];
          pendingEntries.value =
            typeof res.body.pending === "number"
              ? res.body.pending
              : typeof res.body.count === "number"
              ? res.body.count
              : items.length;
          text.value = typeof res.body.text === "string" ? res.body.text : items.map((i) => i.text || "").filter(Boolean).join("\n");
        }
      } catch {
        /* Remote query failed; leave composer empty */
      }
    }
  } else {
    try {
      const init = await interjectInit(session);
      if (disposed) return;
      if (!windowLiveSettings().themeApplied) applyTheme(init.theme);
      if (!windowLiveSettings().languageApplied) applyLanguage(init.lang);
      text.value = init.text;
      pendingEntries.value = init.entries;
      attachments.reset(init.attachments);
    } catch {
      /* daemon 不可达：保持空预填，提交时后端兜底重试 */
    }
  }
  if (disposed) return;
  const offDragDrop = await getCurrentWebview().onDragDropEvent((event) => {
    if (event.payload.type === "drop") attachments.appendPaths(event.payload.paths);
  });
  if (disposed) {
    offDragDrop();
    return;
  }
  unlistenDragDrop = offDragDrop;
  loaded.value = true;
  // 聚焦输入框、光标移到末尾（预填内容之后继续输入）。
  requestAnimationFrame(() => {
    const el = textarea.value;
    if (el) {
      el.focus();
      el.setSelectionRange(el.value.length, el.value.length);
    }
  });
});

onBeforeUnmount(() => {
  disposed = true;
  unlistenDragDrop?.();
  v7Off?.();
  v7Client?.close();
  v7Client = null;
});
</script>

<template>
  <div class="interject" @keydown="onKeydown" @paste="attachments.onPaste">
    <header class="ij-header" data-tauri-drag-region>
      <span class="ij-title" data-tauri-drag-region>{{ t("interject.title") }}</span>
      <span v-if="isRemote" class="kind-badge" data-testid="interject-target-host">{{ targetHost }}</span>
      <span v-if="kind" class="kind-badge has-badge">
        <BrandBadge :id="resolveAgentBadgeId(kind)" size="chip" />
        <span>{{ kindLabel(kind) }}</span>
      </span>
      <span v-if="project" class="ij-project" :title="project">{{ project }}</span>
    </header>

    <div class="ij-body">
      <p v-if="submitError" class="ij-error" role="alert">{{ submitError }}</p>
      <p class="ij-hint">{{ t("interject.hint") }}</p>
      <div class="answer-composer ij-composer">
        <div class="input-wrap">
          <textarea
            ref="textarea"
            v-model="text"
            class="textarea"
            :placeholder="t('interject.placeholder')"
            :disabled="!loaded || sending"
            spellcheck="false"
          />
          <button
            class="img-btn"
            type="button"
            :title="t('interject.addAttachment')"
            :aria-label="t('interject.addAttachment')"
            :disabled="sending || attachments.busy.value"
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
          @remove-image="attachments.removeComposerImage"
          @remove-file="attachments.removeComposerFile"
          @image-error="attachments.onComposerImageError"
        />
        <p v-if="attachments.error.value" class="ij-error" role="alert">
          {{ attachments.error.value }}
        </p>
      </div>
    </div>

    <footer class="footer ij-footer" data-tauri-drag-region>
      <button type="button" class="btn" :disabled="sending" @click="cancel">
        {{ t("common.cancel") }} <kbd class="sc">{{ cancelShortcut }}</kbd>
      </button>
      <span v-if="pendingEntries > 0" class="ij-pending">
        {{ t("interject.overwriteNote", { n: pendingEntries }) }}
      </span>
      <span class="spacer" />
      <button type="button" class="btn btn-primary" :disabled="!canSend" @click="send">
        {{ t("popup.send") }} <kbd class="sc">{{ submitShortcut }}</kbd>
      </button>
    </footer>
  </div>
</template>

<style scoped>
.interject {
  display: flex;
  flex-direction: column;
  height: 100%;
  color: var(--text-primary);
}
.ij-header {
  flex: 0 0 auto;
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 10px 14px;
  border-bottom: var(--hairline) solid var(--border);
}
.macos .ij-header {
  padding-top: 30px;
}
.ij-title {
  font-size: 14px;
  font-weight: 600;
  white-space: nowrap;
}
.kind-badge {
  flex: 0 0 auto;
  padding: 1px 7px;
  border-radius: 5px;
  font-size: 10px;
  font-weight: 600;
  background: color-mix(in srgb, var(--text-primary) 9%, transparent);
  color: var(--text-secondary);
  white-space: nowrap;
}
.kind-badge.has-badge {
  display: inline-flex;
  align-items: center;
  gap: 5px;
  height: 20px;
  padding: 0 7px 0 3.5px;
  border-radius: 6px;
  font-size: 11px;
  color: var(--text-primary);
}
.ij-project {
  flex: 1 1 auto;
  min-width: 0;
  font-size: 12px;
  color: var(--text-secondary);
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
  text-align: right;
}
.ij-body {
  flex: 1 1 auto;
  min-height: 0;
  display: flex;
  flex-direction: column;
  gap: 8px;
  padding: 12px 14px 5px;
  overflow-y: auto;
}
.ij-body :deep(.reply-files) {
  margin-top: 0;
}
.ij-composer {
  flex: 1 1 auto;
  display: flex;
  flex-direction: column;
  gap: var(--space-3);
  min-width: 0;
}
.ij-composer .input-wrap {
  position: relative;
  display: flex;
  flex: 1 1 auto;
  min-height: 96px;
}
.ij-composer .input-wrap::after {
  content: "";
  position: absolute;
  inset: 0;
  z-index: 2;
  border-radius: var(--radius-md);
  pointer-events: none;
}
.ij-composer .input-wrap:focus-within::after {
  box-shadow: var(--focus-ring);
}
.ij-composer .textarea {
  flex: 1 1 auto;
  min-height: 96px;
  max-height: none;
}
.ij-composer .textarea:focus,
.ij-composer .textarea:focus-visible {
  box-shadow: var(--clickable-shadow);
}
.ij-composer .img-btn {
  position: absolute;
  right: 8px;
  bottom: 8px;
  width: 26px;
  height: 26px;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  border: none;
  border-radius: 7px;
  background: transparent;
  color: var(--text-secondary);
  cursor: default;
}
.ij-composer .img-btn:hover {
  background: var(--bg-elevated);
  color: var(--text-primary);
}
.ij-composer .img-btn svg {
  width: 17px;
  height: 17px;
}
.ij-error {
  margin: 0;
  color: var(--danger, #d70015);
  font-size: 11px;
}
.ij-hint {
  flex: 0 0 auto;
  margin: 0;
  font-size: 11px;
  color: var(--text-secondary);
}
.ij-footer {
  flex: 0 0 auto;
  display: flex;
  align-items: center;
  gap: var(--space-2);
  padding: var(--space-3) var(--space-4);
  min-width: 0;
  border-top: none;
  background: transparent;
}
.ij-footer .spacer {
  flex: 1 1 auto;
  pointer-events: none;
}
.ij-footer .btn {
  white-space: nowrap;
}
.ij-pending {
  flex: 1 1 auto;
  min-width: 0;
  font-size: 11px;
  color: #c77700;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}
</style>
