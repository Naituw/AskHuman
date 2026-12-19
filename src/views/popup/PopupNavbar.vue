<script setup lang="ts">
import RenderedMarkdown from "../../components/RenderedMarkdown.vue";
// 顶部导航栏：来源头部（agent/workspace 胶囊 + 相对时间）+ 右侧动作（自更新入口/置顶/待办/
// 历史/设置）。多根组件：navbar 之外还含自更新浮层背板与「更新待生效」横条（保持 .popup 的
// flex 子级顺序）。待办按钮直接打开待办窗口（预选当前项目）；在页内清单里添加待办见
// docs/specs/todo-list-actions.md。
// A remote popup keeps both shortcuts: the Agents button opens the origin Mac's session, and the todo button goes to
// the page's own todo list (that Mac's project has no Todos window here), offered only while the page has one.
import { computed, ref, watch } from "vue";
import DeviceIcon from "../../components/DeviceIcon.vue";
import MarkLabelPill from "../../components/MarkLabelPill.vue";
import SessionMarkEditor from "../../components/SessionMarkEditor.vue";
import SessionIcon from "../../components/SessionIcon.vue";
import TitleHistoryMenu from "../../components/TitleHistoryMenu.vue";
import { isMac } from "../../lib/platform";
import { useSessionMarks } from "../../lib/useSessionMarks";
import { useSessionTitleTimeline } from "../../lib/useSessionTitleTimeline";
import type { AgentKind } from "../../lib/types";
import BrandBadge from "../setup/BrandBadge.vue";
import { resolveAgentBadgeId } from "../setup/brandBadges";
import InboxRowMenu from "./InboxRowMenu.vue";
import SessionToolMenuItems from "./SessionToolMenuItems.vue";
import SourcePopover from "./SourcePopover.vue";
import { SESSION_TOOL_ICONS, type SessionTool } from "./sessionTools";
import { useI18n } from "vue-i18n";
import { usePopupContext } from "./context";
import { useWorkspace } from "./inboxWorkspace";
import { usePopupWindowTitle } from "./usePopupWindowTitle";

defineProps<{ grouped: boolean }>();

const { t } = useI18n();
const {
  request,
  isRemote,
  remoteHostId,
  remoteHostName,
  remoteHostIcon,
  scrolled,
  agentInline,
  headerPrefix,
  headerSuffix,
  agentKind,
  agentLabel,
  sourceName,
  agentSessionId,
  agentSessionTitle,
  popupRequestId,
  popupActive,
  callerCwd,
  agentFocusable,
  onFocusAgentTerminal,
  projectName,
  projectPath,
  onOpenWorkspace,
  popupTimeRel,
  popupTimeAbs,
  createdAtMs,
  updateAvailable,
  updatePending,
  updateLatest,
  updateApplyMode,
  updatePopoverOpen,
  updating,
  updateStarted,
  updateError,
  updateNotesHtml,
  toggleUpdatePopover,
  applyUpdateFromPopup,
  dismissUpdateVersion,
  onContentClick,
  pinned,
  togglePin,
  shrinkAvailable,
  shrinkWindow,
  agentConsoleAvailable,
  openAgentConsoleWindow,
  todosShortcutAvailable,
  onTodosShortcut,
  openHistoryWindow,
  sessionHistory,
  openSettingsWindow,
} = usePopupContext();

const persistent = useWorkspace();
const sourceBadgeId = computed(() => resolveAgentBadgeId(agentKind?.value));

// The mark of this page's session, drawn on the avatar of the strip chip, and its editor (docs/specs/session-marks.md).
// A session of another Mac wears the mark that Mac sent, and that Mac applies a change to it.
const { markOf } = useSessionMarks();
// The Mac this page's session belongs to: none for this one, and `undefined` for a remote page that does not say which.
const sessionHost = computed(() => (isRemote?.value ? remoteHostId?.value || undefined : null));
const sessionMark = computed(() => (sessionHost.value === undefined || !agentKind?.value || !agentSessionId?.value ? null : markOf(agentKind.value, agentSessionId.value, sessionHost.value)));
const editing = ref<{ agentKind: AgentKind; sessionId: string; hostId?: string; hostName?: string; title: string; x: number; y: number } | null>(null);
function editSession(at: { x: number; y: number }) {
  const sessionId = agentSessionId?.value?.trim();
  if (!agentKind?.value || !sessionId || sessionHost.value === undefined) return;
  editing.value = {
    agentKind: agentKind.value as AgentKind,
    sessionId,
    ...(sessionHost.value ? { hostId: sessionHost.value, hostName: remoteHostName?.value || undefined } : {}),
    title: (agentSessionTitle?.value || "").trim(),
    ...at,
  };
}
// The end of a persistent page's heading has a button for each window that shows what the page is about: History on its
// session, Todos on its project. Where the strip has no room for them they fold into a "more" button (a container query in
// workspace.css), and its menu holds the same entries. The Agent window, the mark and what the session card and the project
// card hold (the id, the folder, the terminal) are not offered here.
const more = ref<{ anchor: HTMLElement; x: number; y: number } | null>(null);
function toggleMore(event: MouseEvent) {
  const anchor = event.currentTarget as HTMLElement;
  const { right, bottom } = anchor.getBoundingClientRect();
  more.value = more.value ? null : { anchor, x: right, y: bottom + 4 };
}
const sessionHistoryOpen = computed(() => !!sessionHistory?.open.value);
const headerTools = computed<SessionTool[]>(() => ["history", ...(todosShortcutAvailable?.value ? ["todos" as const] : [])]);
const toolLabel = (tool: SessionTool) => {
  if (tool === "history" && sessionHistory) {
    return t(sessionHistoryOpen.value ? "popup.sessionHistory.hide" : "popup.sessionHistory.show");
  }
  return t(`popup.sessionTools.${tool}`);
};
function chooseTool(tool: SessionTool) {
  more.value = null;
  if (tool === "history") {
    if (sessionHistory) void sessionHistory.toggle();
    else openHistoryWindow?.();
  } else if (tool === "todos") {
    void onTodosShortcut?.();
  }
}
// A page that stops being the open one takes its menu with it.
watch(() => popupActive?.value, active => { if (!active) more.value = null; });
const directSourceLabel = computed(() => (!agentLabel?.value ? (sourceName?.value || "").trim() : ""));

// The Agent session title: drawn in the title strip on macOS, written into the native window title elsewhere.
const sessionTitle = computed(() => {
  const development = request.value?.message.development;
  return development
    ? `${t(development.testProfile ? "development.testProfile" : "development.verification")} · ${development.worktree.replace(/\\/g, "/").split("/").filter(Boolean).pop()}`
    : (agentSessionTitle.value || "").trim();
});
usePopupWindowTitle(sessionTitle, popupActive);

// The titles this session has had (docs/specs/session-title-sync.md §7.2): a button beside the strip title opens them once
// there are two. Only macOS draws the strip, a Dev verification popup shows its own title, and a session of another Mac
// has no history here, so those look nothing up.
const titles = useSessionTitleTimeline({
  agentKind: () => agentKind?.value,
  sessionId: () => agentSessionId?.value,
  title: () => agentSessionTitle?.value,
  enabled: () => isMac && !!popupActive?.value && !isRemote?.value && !request.value?.message.development,
});
</script>

<template>
  <header class="navbar" :class="{ scrolled }" :data-tauri-drag-region="persistent ? 'deep' : ''">
    <!-- macOS only (CSS): the Agent session title in the title strip beside the traffic lights. It is out of flow, so it adds no height and a late title shifts nothing. -->
    <div v-if="persistent" class="workspace-heading" data-tauri-drag-region="deep">
      <SourcePopover kind="agent" :request-id="popupRequestId" :active="popupActive" :label="agentLabel || directSourceLabel || 'AskHuman'"
        :agent-kind="agentKind" :session-id="agentSessionId" :session-title="sessionTitle" :remote="remoteHostName || undefined" :host-id="remoteHostId || undefined" :received-at="grouped ? undefined : createdAtMs"
        :can-focus-terminal="agentFocusable" @focus-terminal="onFocusAgentTerminal" @edit-session="editSession" click-only v-slot="{open}">
        <button type="button" class="brand-chip workspace-session" aria-haspopup="dialog" :aria-expanded="open">
          <BrandBadge :id="sourceBadgeId" size="list" :mark="sessionMark" />
          <strong>{{ sessionTitle || agentLabel || directSourceLabel || headerPrefix }}</strong>
          <MarkLabelPill :mark="sessionMark" />
          <svg viewBox="0 0 16 16"><path d="m4 6 4 4 4-4"/></svg>
          <time v-if="popupTimeRel && !grouped">{{ popupTimeRel }}</time>
        </button>
      </SourcePopover>
      <span v-if="remoteHostName" class="workspace-host">
        <DeviceIcon :icon="remoteHostIcon" fallback="imac" />
        <span>{{ remoteHostName }}</span>
      </span>
      <SourcePopover v-if="projectName" kind="project" :request-id="popupRequestId" :active="popupActive"
        :label="projectName" :project="projectPath" :caller-cwd="callerCwd" :remote="remoteHostName || undefined"
        click-only @open-project="onOpenWorkspace" v-slot="{open}">
        <button type="button" class="brand-chip workspace-folder" :aria-label="projectName" :aria-expanded="open">
          <svg viewBox="0 0 24 24" aria-hidden="true"><path d="M3 7V5a1 1 0 011-1h6l2 3h8a1 1 0 011 1v11H3ZM3 10h18"/></svg>
          <span>{{ projectName }}</span>
        </button>
      </SourcePopover>
      <span class="heading-tools" :class="{ joined: !!projectName }">
        <button
          v-for="tool in headerTools"
          :key="tool"
          type="button"
          class="heading-tool"
          :class="{ active: tool === 'history' && sessionHistoryOpen }"
          :data-session-tool="tool"
          :aria-label="toolLabel(tool)"
          :aria-pressed="tool === 'history' ? sessionHistoryOpen : undefined"
          :title="toolLabel(tool)"
          @click="chooseTool(tool)"
        >
          <svg viewBox="0 0 24 24" aria-hidden="true"><path :d="SESSION_TOOL_ICONS[tool]" /></svg>
        </button>
      </span>
      <button type="button" class="workspace-more" :class="{ joined: !!projectName }" :aria-label="t('popup.workspace.more')" :title="t('popup.workspace.more')"
        aria-haspopup="menu" :aria-expanded="!!more" @click="toggleMore">
        <svg viewBox="0 0 24 24" aria-hidden="true"><circle cx="5" cy="12" r="1"/><circle cx="12" cy="12" r="1"/><circle cx="19" cy="12" r="1"/></svg>
      </button>
      <InboxRowMenu v-if="more" v-bind="more" persistent :row-actions="false" @close="more = null">
        <SessionToolMenuItems :tools="headerTools" @choose="chooseTool" />
      </InboxRowMenu>
    </div>
    <Transition v-if="!persistent" name="session-strip">
      <div v-if="sessionTitle" class="session-strip">
        <SessionIcon />
        <span class="session-strip-title">{{ sessionTitle }}</span>
        <TitleHistoryMenu
          v-if="titles.periods.value.length >= 2"
          :periods="titles.periods.value"
          :agent-kind="agentKind ?? ''"
          :session-id="agentSessionId ?? ''"
        />
      </div>
    </Transition>
    <span v-if="!persistent" class="brand" :class="{ inline: agentInline }">
      <span class="brand-dot"></span>
      <span class="brand-title">{{ headerPrefix }}</span>
      <span
        v-if="remoteHostName"
        class="brand-chip brand-mac"
        data-testid="popup-mac-badge"
        :title="remoteHostName"
      >
        <DeviceIcon :icon="remoteHostIcon" fallback="imac" />
        <span class="chip-text">{{ remoteHostName }}</span>
      </span>
      <SourcePopover v-if="agentLabel && !isRemote" kind="agent" :request-id="popupRequestId" :active="popupActive" :enabled="!!agentSessionId" :label="agentLabel" :agent-kind="agentKind" :session-id="agentSessionId" :session-title="agentSessionTitle">
      <component
        :is="agentFocusable ? 'button' : 'span'"
        v-if="agentLabel"
        class="brand-chip brand-agent has-badge"
        :class="{ clickable: agentFocusable }"
        :type="agentFocusable ? 'button' : undefined"
        :tabindex="agentFocusable ? undefined : 0"
        :title="!agentSessionId && agentFocusable ? t('agents.focusTerminal') : undefined"
        @click="onFocusAgentTerminal"
      >
        <BrandBadge :id="sourceBadgeId" size="chip" />
        <span class="chip-text">{{ agentLabel }}</span>
        <svg
          v-if="agentFocusable"
          class="chip-arrow"
          viewBox="0 0 10 10"
          aria-hidden="true"
        >
          <path
            d="M3 7 L7 3 M4 3 H7 V6"
            fill="none"
            stroke="currentColor"
            stroke-width="1.2"
            stroke-linecap="round"
            stroke-linejoin="round"
          />
        </svg>
      </component>
      </SourcePopover>
      <span
        v-else-if="agentLabel"
        class="brand-chip brand-agent has-badge"
      >
        <BrandBadge :id="sourceBadgeId" size="chip" />
        <span class="chip-text">{{ agentLabel }}</span>
      </span>
      <span
        v-else-if="directSourceLabel"
        class="brand-chip brand-agent has-badge"
      >
        <BrandBadge id="askhuman" size="chip" />
        <span class="chip-text">{{ directSourceLabel }}</span>
      </span>
      <SourcePopover v-if="projectName && !isRemote" kind="project" :request-id="popupRequestId" :active="popupActive" :label="projectName" :project="projectPath" :caller-cwd="callerCwd">
      <button
        v-if="projectName"
        type="button"
        class="brand-chip brand-workspace clickable"
        @click="onOpenWorkspace"
      >
        <span class="chip-text">{{ projectName }}</span>
        <svg class="chip-arrow" viewBox="0 0 10 10" aria-hidden="true">
          <path
            d="M3 7 L7 3 M4 3 H7 V6"
            fill="none"
            stroke="currentColor"
            stroke-width="1.2"
            stroke-linecap="round"
            stroke-linejoin="round"
          />
        </svg>
      </button>
      </SourcePopover>
      <span
        v-else-if="projectName"
        class="brand-chip brand-workspace"
        :title="projectName"
      >
        <span class="chip-text">{{ projectName }}</span>
      </span>
      <span v-if="headerSuffix" class="brand-title brand-suffix">{{
        headerSuffix
      }}</span>
      <!-- On a note group page every card says when its note came, so the oldest one's time would only mislead. -->
      <span
        v-if="popupTimeRel && !grouped"
        class="brand-time"
        :title="popupTimeAbs"
        >· {{ popupTimeRel }}</span
      >
    </span>
    <span v-if="!persistent || updateAvailable" class="nav-actions">
      <span class="nav-actions-btns">
        <div v-if="updateAvailable" class="update-wrap">
          <button
            class="nav-btn update-btn"
            type="button"
            :title="t('popup.nav.update')"
            @click.stop="toggleUpdatePopover"
          >
            <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round">
              <path d="M12 3v12" />
              <path d="M7 10l5 5 5-5" />
              <path d="M5 21h14" />
            </svg>
            <span class="update-dot"></span>
          </button>
          <div v-if="updatePopoverOpen" class="update-popover" data-tauri-drag-region="false" @click.stop>
            <p class="up-title">
              {{ t("popup.update.title", { version: updateLatest }) }}
            </p>
            <RenderedMarkdown
              v-if="updateNotesHtml"
              class="up-notes"
              :html="updateNotesHtml"
              @click="onContentClick"
            />
            <p v-else class="up-notes muted">{{ t("popup.update.noNotes") }}</p>
            <p class="up-hint">
              {{
                updateApplyMode === "externallyManaged"
                  ? t("popup.update.externallyManagedHint")
                  : updateApplyMode !== "automatic"
                  ? t("popup.update.manualHint")
                  : updateStarted
                  ? t("popup.update.startedHint")
                  : t("popup.update.applyHint")
              }}
            </p>
            <p v-if="updateError" class="up-error">{{ updateError }}</p>
            <div class="up-actions">
              <button
                class="btn"
                type="button"
                data-testid="update-dismiss"
                :title="t('popup.update.dismissHint')"
                :disabled="updating || updateStarted"
                @click="dismissUpdateVersion"
              >
                {{ t("popup.update.dismiss") }}
              </button>
              <button
                class="btn btn-primary"
                type="button"
                :disabled="updating || updateStarted"
                @click="applyUpdateFromPopup"
              >
                {{
                  updateApplyMode === "externallyManaged"
                    ? t("popup.update.externallyManagedButton")
                    : updateApplyMode !== "automatic"
                    ? t("popup.update.manualButton")
                    : updating
                    ? t("popup.update.updating")
                    : t("popup.update.button")
                }}
              </button>
            </div>
          </div>
        </div>
        <!-- 合并窗口的 peek（只剩「稍后答」）且没有 Sidebar 时，缩回小窗的入口放在图钉旁；显隐由 CSS 按窗口状态决定 -->
        <template v-if="!persistent">
        <button
          v-if="shrinkAvailable"
          class="nav-btn nav-shrink"
          type="button"
          :title="t('popup.inbox.shrink')"
          :aria-label="t('popup.inbox.shrink')"
          @click="shrinkWindow"
        >
          <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round">
            <path d="M4 14h6v6M20 10h-6V4M14 10l7-7M3 21l7-7" />
          </svg>
        </button>
        <button
          class="nav-btn"
          :class="{ active: pinned }"
          type="button"
          :title="t('popup.nav.pin')"
          @click="togglePin"
        >
          <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round">
            <path d="M12 17v5" />
            <path d="M9 10.8a2 2 0 0 1-1.1 1.8l-1.8.9A2 2 0 0 0 5 15.2V16a1 1 0 0 0 1 1h12a1 1 0 0 0 1-1v-.8a2 2 0 0 0-1.1-1.8l-1.8-.9A2 2 0 0 1 15 10.8V7a1 1 0 0 1 1-1 2 2 0 0 0 0-4H8a2 2 0 0 0 0 4 1 1 0 0 1 1 1z" />
          </svg>
        </button>
        <button
          v-if="agentConsoleAvailable"
          class="nav-btn"
          type="button"
          :title="t('popup.nav.agentConsole')"
          :aria-label="t('popup.nav.agentConsole')"
          @click="openAgentConsoleWindow"
        >
          <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round">
            <rect x="3" y="4" width="18" height="16" rx="3" />
            <path d="M7 13h2l2-4 3 7 2-4h2" />
          </svg>
        </button>
        <button
          v-if="todosShortcutAvailable"
          class="nav-btn"
          type="button"
          :title="t('popup.nav.todos')"
          @click="onTodosShortcut"
        >
          <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round">
            <rect x="3" y="4" width="18" height="16" rx="3" />
            <path d="M7 10l2 2 3-3" />
            <path d="M14.5 10.5H18M7 16h11" />
          </svg>
        </button>
        <button
          class="nav-btn"
          :class="{ active: sessionHistoryOpen }"
          type="button"
          :aria-pressed="sessionHistoryOpen"
          :title="sessionHistory ? t(sessionHistoryOpen ? 'popup.sessionHistory.hide' : 'popup.sessionHistory.show') : t('popup.nav.history')"
          @click="sessionHistory ? sessionHistory.toggle() : openHistoryWindow?.()"
        >
          <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round">
            <path d="M3 3v5h5" />
            <path d="M3.05 13a9 9 0 1 0 2.5-6.36L3 8" />
            <path d="M12 7v5l3 2" />
          </svg>
        </button>
        <button
          class="nav-btn"
          type="button"
          :title="t('popup.nav.settings')"
          @click="openSettingsWindow"
        >
          <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round">
            <circle cx="12" cy="12" r="3" />
            <path d="M19.4 15a1.6 1.6 0 0 0 .3 1.8l.1.1a2 2 0 1 1-2.8 2.8l-.1-.1a1.6 1.6 0 0 0-1.8-.3 1.6 1.6 0 0 0-1 1.5V21a2 2 0 0 1-4 0v-.1a1.6 1.6 0 0 0-1-1.5 1.6 1.6 0 0 0-1.8.3l-.1.1a2 2 0 1 1-2.8-2.8l.1-.1a1.6 1.6 0 0 0 .3-1.8 1.6 1.6 0 0 0-1.5-1H3a2 2 0 0 1 0-4h.1a1.6 1.6 0 0 0 1.5-1 1.6 1.6 0 0 0-.3-1.8l-.1-.1a2 2 0 1 1 2.8-2.8l.1.1a1.6 1.6 0 0 0 1.8.3H9a1.6 1.6 0 0 0 1-1.5V3a2 2 0 0 1 4 0v.1a1.6 1.6 0 0 0 1 1.5 1.6 1.6 0 0 0 1.8-.3l.1-.1a2 2 0 1 1 2.8 2.8l-.1.1a1.6 1.6 0 0 0-.3 1.8V9a1.6 1.6 0 0 0 1.5 1H21a2 2 0 0 1 0 4h-.1a1.6 1.6 0 0 0-1.5 1z" />
          </svg>
        </button>
        </template>
      </span>
    </span>
  </header>
  <div
    v-if="updatePopoverOpen"
    class="update-backdrop"
    @click="updatePopoverOpen = false"
  ></div>
  <div v-if="updatePending && !persistent" class="update-pending-banner">
    {{ t("popup.update.pendingBanner") }}
  </div>
  <SessionMarkEditor v-if="editing" v-bind="editing" @close="editing = null" />
</template>

<style>
/*
 * The Agent session title (docs/specs/popup-session-info.md). macOS only: Windows / Linux show it in the
 * native window title instead.
 *
 * It sits in the title strip the traffic lights leave empty (the navbar's 30px top padding in popup.css),
 * centered between the lights and the right edge. It is out of flow, so it adds no height and a title that
 * arrives late moves nothing, and with no title the window is exactly as it was. It is display only: pointer
 * events pass through to the draggable navbar, and the full title stays in the Agent chip's hover card. The one
 * exception is the title-history button beside it (docs/specs/session-title-sync.md §7.2), which takes pointer
 * events itself and so leaves the rest of the strip a place to drag the window by.
 */
.session-strip {
  display: none;
}
.macos .navbar {
  position: relative;
}
.macos .session-strip {
  position: absolute;
  top: 0;
  left: 0;
  right: 0;
  height: 30px;
  /* Clear the traffic lights on the left and mirror it on the right so the title stays centered. */
  padding: 0 88px;
  display: flex;
  align-items: center;
  justify-content: center;
  gap: 5px;
  pointer-events: none;
  font-size: 12px;
  line-height: 16px;
  font-weight: 500;
  letter-spacing: 0.1px;
  color: var(--text-secondary);
}
.session-strip svg {
  flex: none;
  width: 12px;
  height: 12px;
  fill: none;
  stroke: currentColor;
  stroke-width: 1.5;
  stroke-linecap: round;
  stroke-linejoin: round;
}
.session-strip-title {
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.session-strip-enter-active {
  transition: opacity 180ms ease;
}
.session-strip-enter-from {
  opacity: 0;
}
@media (prefers-reduced-motion: reduce) {
  .session-strip-enter-active {
    transition: none;
  }
}
</style>
