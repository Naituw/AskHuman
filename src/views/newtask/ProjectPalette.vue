<script setup lang="ts">
// Floating Command-Palette project picker for New Task (Scheme C).
// Enforces Device -> Project hierarchy, 0px search-box stability, and a strictly deduplicated
// Top-4 Frequent Cards + Other Projects list when unfiltered.
import { computed, nextTick, onBeforeUnmount, onMounted, ref, watch } from "vue";
import { useI18n } from "vue-i18n";
import DeviceIcon from "../../components/DeviceIcon.vue";
import type { ConsoleHost } from "../../lib/desktopV7";
import { displayProjectPath, isInProject } from "../../lib/projectPath";
import type { NewTaskProject } from "../../lib/types";

const props = defineProps<{
  open: boolean;
  hosts: readonly ConsoleHost[];
  browseHost: string;
  selectedHost: string;
  selectedProject: string;
  projects: readonly NewTaskProject[];
  todoCounts?: Readonly<Record<string, number>>;
  pinningPaths?: readonly string[];
  loading?: boolean;
  error?: string;
  offlineHostName?: string;
  /** Render flat inside the centered New Task sheet without its own scrim, card chrome, or header row. */
  embedded?: boolean;
}>();

const emit = defineEmits<{
  selectHost: [hostId: string];
  selectProject: [projectPath: string];
  togglePin: [project: NewTaskProject];
  cancel: [];
}>();

const { t } = useI18n();
const dialogCard = ref<HTMLElement | null>(null);
const searchInput = ref<HTMLInputElement | null>(null);
const scrollBody = ref<HTMLElement | null>(null);
const query = ref("");
// Track active item by project path so pin-induced reordering keeps the same project active
// and allows restoring focus when a button moves between Top-4 cards and Other projects.
const kbdPath = ref("");
const pendingPinFocusPath = ref<string | null>(null);

function shownPathOf(project: NewTaskProject): string {
  return displayProjectPath(project.displayPath || project.path);
}

// Deduplicate by wire path while preserving pinned-first ordering.
const orderedProjects = computed<NewTaskProject[]>(() => {
  const seen = new Set<string>();
  const pinned: NewTaskProject[] = [];
  const rest: NewTaskProject[] = [];
  for (const project of props.projects) {
    if (!project.path || seen.has(project.path)) continue;
    seen.add(project.path);
    if (project.pinned) pinned.push(project);
    else rest.push(project);
  }
  return [...pinned, ...rest];
});

const needle = computed(() => query.value.trim().toLowerCase());

const filteredProjects = computed<NewTaskProject[]>(() => {
  if (!needle.value) return orderedProjects.value;
  return orderedProjects.value.filter((project) => {
    const label = project.label.toLowerCase();
    const shown = shownPathOf(project).toLowerCase();
    return label.includes(needle.value) || shown.includes(needle.value);
  });
});

// Top 4 frequent cards when unfiltered; the list below strictly excludes these 4 items.
const showTopCards = computed(() => !needle.value && orderedProjects.value.length > 0);
const topProjects = computed<NewTaskProject[]>(() =>
  showTopCards.value ? orderedProjects.value.slice(0, 4) : [],
);
const restProjects = computed<NewTaskProject[]>(() =>
  showTopCards.value ? orderedProjects.value.slice(4) : filteredProjects.value,
);

const navigableProjects = computed<NewTaskProject[]>(() =>
  showTopCards.value ? [...topProjects.value, ...restProjects.value] : filteredProjects.value,
);
const kbdIndex = computed<number>(() => {
  const items = navigableProjects.value;
  if (!items.length || !kbdPath.value) return -1;
  return items.findIndex((p) => p.path === kbdPath.value);
});

const listVisible = computed(
  () => !props.offlineHostName && !props.loading && !props.error && navigableProjects.value.length > 0,
);
const canPin = computed(() => props.browseHost === "local");

function isPinning(path: string): boolean {
  return Boolean(props.pinningPaths?.includes(path));
}

function todoCountOf(project: NewTaskProject): number {
  if (props.browseHost !== "local" || !props.todoCounts) return 0;
  const shown = shownPathOf(project);
  if (props.todoCounts[shown] !== undefined) return props.todoCounts[shown];
  if (props.todoCounts[project.path] !== undefined) return props.todoCounts[project.path];
  for (const [key, count] of Object.entries(props.todoCounts)) {
    if (isInProject(shown, key)) return count;
  }
  return 0;
}

function isCurrent(project: NewTaskProject): boolean {
  return props.selectedHost === props.browseHost && props.selectedProject === project.path;
}

function pick(project: NewTaskProject): void {
  emit("selectProject", project.path);
}

function pinActionLabel(project: NewTaskProject): string {
  const action = t(project.pinned ? "settings.agentTasks.unpin" : "settings.agentTasks.pin");
  return `${action}: ${project.label}`;
}

function todoCountLabel(count: number): string {
  return t("newTask.todoCount", { n: count }, count);
}

function togglePin(project: NewTaskProject): void {
  kbdPath.value = project.path;
  pendingPinFocusPath.value = project.path;
  emit("togglePin", project);
}

function clearSearch(): void {
  query.value = "";
  kbdPath.value = "";
  searchInput.value?.focus();
}

function findButtonByDataset(attr: "pinPath" | "projectPath", path: string): HTMLButtonElement | null {
  const selector = attr === "pinPath" ? "button[data-pin-path]" : "button[data-project-path]";
  const buttons = scrollBody.value?.querySelectorAll<HTMLButtonElement>(selector);
  if (!buttons) return null;
  for (const btn of buttons) {
    if (btn.dataset[attr] === path) return btn;
  }
  return null;
}

function scrollActiveIntoView(moveFocus = false): void {
  void nextTick(() => {
    const active = scrollBody.value?.querySelector<HTMLElement>('button[data-project-path].kbd-active');
    active?.scrollIntoView?.({ block: "nearest" });
    if (moveFocus) active?.focus({ preventScroll: true });
  });
}

function onDialogKeydown(event: KeyboardEvent): void {
  if (event.isComposing || event.keyCode === 229) return;
  if (event.key === "Escape") {
    event.preventDefault();
    event.stopPropagation();
    emit("cancel");
    return;
  }
  if (event.key === "Tab" && dialogCard.value) {
    const focusables = Array.from(
      dialogCard.value.querySelectorAll<HTMLElement>(
        'button:not([disabled]), input:not([disabled]), [tabindex]:not([tabindex="-1"])',
      ),
    );
    if (focusables.length) {
      const first = focusables[0];
      const last = focusables[focusables.length - 1];
      if (event.shiftKey && document.activeElement === first) {
        event.preventDefault();
        last.focus();
      } else if (!event.shiftKey && document.activeElement === last) {
        event.preventDefault();
        first.focus();
      }
    }
    return;
  }
  if (!listVisible.value) return;
  const items = navigableProjects.value;
  const inSearch = event.target === searchInput.value;
  if (event.key === "ArrowDown") {
    event.preventDefault();
    event.stopPropagation();
    const nextIdx = kbdIndex.value < 0 ? 0 : (kbdIndex.value + 1) % items.length;
    kbdPath.value = items[nextIdx]?.path ?? "";
    scrollActiveIntoView(!inSearch);
  } else if (event.key === "ArrowUp") {
    event.preventDefault();
    event.stopPropagation();
    const nextIdx = kbdIndex.value < 0 ? items.length - 1 : (kbdIndex.value - 1 + items.length) % items.length;
    kbdPath.value = items[nextIdx]?.path ?? "";
    scrollActiveIntoView(!inSearch);
  } else if (event.key === "Enter" && (inSearch || event.target === dialogCard.value)) {
    event.preventDefault();
    event.stopPropagation();
    const target = kbdIndex.value >= 0 ? items[kbdIndex.value] : (needle.value ? items[0] : undefined);
    if (target) pick(target);
  }
}

watch(
  () => props.open,
  (open) => {
    if (!open) {
      pendingPinFocusPath.value = null;
      return;
    }
    query.value = "";
    // Leave both the search box and project cards unhighlighted on initial open; focus the
    // dialog container silently so Esc and arrow navigation still work from the keyboard.
    kbdPath.value = "";
    pendingPinFocusPath.value = null;
    void nextTick(() => dialogCard.value?.focus({ preventScroll: true }));
  },
  { immediate: true },
);

watch([() => props.browseHost, needle], () => {
  kbdPath.value = needle.value ? (navigableProjects.value[0]?.path ?? "") : "";
  pendingPinFocusPath.value = null;
});

watch(
  navigableProjects,
  (items) => {
    const focusPath = pendingPinFocusPath.value;
    if (focusPath && props.open && props.browseHost === "local") {
      pendingPinFocusPath.value = null;
      if (items.some((p) => p.path === focusPath)) {
        kbdPath.value = focusPath;
        const activeInsideDialog =
          document.activeElement instanceof HTMLElement &&
          dialogCard.value?.contains(document.activeElement);
        if (!activeInsideDialog || document.activeElement?.getAttribute("data-pin-path") !== focusPath) {
          const btn =
            findButtonByDataset("pinPath", focusPath) ??
            findButtonByDataset("projectPath", focusPath);
          btn?.scrollIntoView?.({ block: "nearest" });
          btn?.focus({ preventScroll: true });
        }
        return;
      }
      const activeInsideDialog =
        document.activeElement instanceof HTMLElement &&
        dialogCard.value?.contains(document.activeElement);
      if (!activeInsideDialog) dialogCard.value?.focus({ preventScroll: true });
    }
    if (!items.length) {
      kbdPath.value = "";
    } else if (kbdPath.value && !items.some((p) => p.path === kbdPath.value)) {
      kbdPath.value = needle.value ? items[0].path : "";
    } else if (!kbdPath.value && needle.value) {
      kbdPath.value = items[0].path;
    }
  },
  { flush: "post" },
);

function onDocumentKeydown(event: KeyboardEvent): void {
  if (!props.open || event.isComposing || event.keyCode === 229) return;
  if (event.key === "Escape") {
    event.preventDefault();
    event.stopPropagation();
    emit("cancel");
  }
}

onMounted(() => {
  document.addEventListener("keydown", onDocumentKeydown);
});

onBeforeUnmount(() => {
  document.removeEventListener("keydown", onDocumentKeydown);
});
</script>

<template>
  <div
    v-if="open"
    :class="embedded ? 'ntc-palette-embedded-wrap' : 'ntc-palette-scrim'"
    data-testid="nt-project-palette"
    @click="!embedded && emit('cancel')"
  >
    <div
      ref="dialogCard"
      :class="embedded ? 'ntc-palette-embedded' : 'ntc-palette-card'"
      :role="embedded ? undefined : 'dialog'"
      :aria-modal="embedded ? undefined : 'true'"
      tabindex="-1"
      :aria-label="t('newTask.chooseProject')"
      @click.stop
      @keydown="onDialogKeydown"
    >
      <div class="ntc-palette-top">
        <div v-if="!embedded" class="ntc-palette-row">
          <span class="ntc-palette-heading" data-testid="nt-palette-heading">{{ t("newTask.chooseProject") }}</span>
          <button
            type="button"
            class="ntc-palette-cancel"
            data-testid="nt-palette-cancel"
            @click="emit('cancel')"
          >
            {{ t("newTask.cancel") }}
          </button>
        </div>

        <div v-if="hosts.length > 1" class="ntc-device-bar" data-testid="nt-target-host" role="tablist">
          <button
            v-for="host in hosts"
            :key="host.hostId"
            type="button"
            role="tab"
            class="ntc-device-tab"
            :class="{ active: browseHost === host.hostId }"
            :aria-selected="browseHost === host.hostId"
            :disabled="!host.online"
            :data-host-id="host.hostId"
            @click="emit('selectHost', host.hostId)"
          >
            <DeviceIcon :icon="host.hostIcon" fallback="imac" />
            <span class="ntc-device-name">{{ host.hostId === "local" ? t("console.macs.thisMac") : (host.hostName || host.hostId) }}</span>
            <span v-if="!host.online" class="ntc-device-off">{{ t("console.macs.offline") }}</span>
          </button>
        </div>

        <div class="ntc-search-wrap">
          <svg class="ntc-search-icon" viewBox="0 0 24 24" aria-hidden="true">
            <circle cx="11" cy="11" r="7" /><path d="m20 20-3.5-3.5" />
          </svg>
          <input
            ref="searchInput"
            v-model="query"
            type="text"
            class="ntc-search-input"
            data-testid="nt-project-search"
            :placeholder="t('newTask.searchProjects')"
            :aria-label="t('newTask.searchProjects')"
          />
          <button
            v-if="query"
            type="button"
            class="ntc-search-clear"
            :aria-label="t('sessionMarks.newTask.clear')"
            @click="clearSearch"
          >
            <svg viewBox="0 0 24 24" aria-hidden="true"><path d="m6 6 12 12M18 6 6 18" /></svg>
          </button>
        </div>
      </div>

      <div ref="scrollBody" class="ntc-palette-scroll">
        <div v-if="offlineHostName" class="ntc-palette-state">
          <p class="nt-error" role="alert">{{ t("newTask.targetMacOffline", { mac: offlineHostName }) }}</p>
        </div>
        <div v-else-if="loading" class="ntc-palette-state">
          <span class="nt-spinner" />
        </div>
        <div v-else-if="error" class="ntc-palette-state">
          <p class="nt-error" role="alert">{{ error }}</p>
        </div>
        <div v-else-if="!orderedProjects.length" class="ntc-palette-state">
          <p class="nt-empty-title">{{ t("newTask.noProjects") }}</p>
          <p class="nt-empty-hint">{{ t("newTask.noProjectsHint") }}</p>
        </div>
        <div v-else-if="!navigableProjects.length" class="ntc-palette-state">
          <p class="nt-empty-hint">{{ t("newTask.noMatchingProjects") }}</p>
        </div>
        <template v-else>
          <div v-if="showTopCards" data-testid="nt-palette-top">
            <div class="ntc-sec-label">
              <span>{{ t("newTask.frequentProjects") }}</span>
              <span>{{ topProjects.length }}</span>
            </div>
            <div class="ntc-top-grid">
              <div
                v-for="(project, idx) in topProjects"
                :key="project.path"
                class="ntc-top-card"
                :class="{ current: isCurrent(project), 'kbd-active': kbdIndex === idx, pinned: project.pinned }"
              >
                <button
                  type="button"
                  class="ntc-top-card-main"
                  :class="{ 'kbd-active': kbdIndex === idx, 'has-pin': canPin || project.pinned }"
                  :data-project-path="project.path"
                  @focus="kbdPath = project.path"
                  @click="pick(project)"
                >
                  <span class="ntc-top-card-head">
                    <span class="ntc-top-card-name">{{ project.label }}</span>
                    <span
                      v-if="todoCountOf(project) > 0"
                      class="ntc-todo-count"
                      :title="todoCountLabel(todoCountOf(project))"
                      :aria-label="todoCountLabel(todoCountOf(project))"
                    >
                      <svg class="ntc-todo-icon" viewBox="0 0 24 24" aria-hidden="true">
                        <rect x="3" y="3" width="18" height="18" rx="4" />
                        <path d="m7 12 3 3 7-7" />
                      </svg>
                      <span>{{ todoCountOf(project) }}</span>
                    </span>
                  </span>
                  <span class="ntc-top-card-path" :title="shownPathOf(project)">
                    {{ shownPathOf(project) }}
                  </span>
                </button>
                <button
                  v-if="canPin"
                  type="button"
                  class="ntc-pin-btn"
                  :class="{ pinned: project.pinned }"
                  :disabled="isPinning(project.path)"
                  :aria-label="pinActionLabel(project)"
                  :aria-pressed="project.pinned"
                  :title="pinActionLabel(project)"
                  :data-pin-path="project.path"
                  @focus="kbdPath = project.path"
                  @click.stop="togglePin(project)"
                >
                  <svg viewBox="0 0 24 24" aria-hidden="true">
                    <path d="m12 3 2.7 5.5 6.1.9-4.4 4.3 1 6.1L12 17l-5.4 2.8 1-6.1-4.4-4.3 6.1-.9Z" />
                  </svg>
                </button>
                <span v-else-if="project.pinned" class="ntc-pin-static" aria-hidden="true">
                  <svg class="ntc-star" viewBox="0 0 24 24">
                    <path d="m12 3 2.7 5.5 6.1.9-4.4 4.3 1 6.1L12 17l-5.4 2.8 1-6.1-4.4-4.3 6.1-.9Z" />
                  </svg>
                </span>
              </div>
            </div>
          </div>

          <div v-if="restProjects.length" data-testid="nt-palette-rest">
            <div class="ntc-sec-label">
              <span>{{ needle ? t("newTask.matchingProjects") : t("newTask.otherProjects") }}</span>
              <span>{{ restProjects.length }}</span>
            </div>
            <div class="ntc-proj-list">
              <div
                v-for="(project, idx) in restProjects"
                :key="project.path"
                class="ntc-proj-row"
                :class="{
                  current: isCurrent(project),
                  'kbd-active': kbdIndex === (showTopCards ? topProjects.length + idx : idx),
                  pinned: project.pinned,
                }"
              >
                <button
                  type="button"
                  class="ntc-proj-row-main"
                  :class="{
                    'kbd-active': kbdIndex === (showTopCards ? topProjects.length + idx : idx),
                    'no-pin': !canPin,
                  }"
                  :data-project-path="project.path"
                  @focus="kbdPath = project.path"
                  @click="pick(project)"
                >
                  <svg class="ntc-folder-icon" viewBox="0 0 24 24" aria-hidden="true">
                    <path d="M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2Z" />
                  </svg>
                  <span class="ntc-proj-row-name">{{ project.label }}</span>
                  <span
                    v-if="todoCountOf(project) > 0"
                    class="ntc-todo-count"
                    :title="todoCountLabel(todoCountOf(project))"
                    :aria-label="todoCountLabel(todoCountOf(project))"
                  >
                    <svg class="ntc-todo-icon" viewBox="0 0 24 24" aria-hidden="true">
                      <rect x="3" y="3" width="18" height="18" rx="4" />
                      <path d="m7 12 3 3 7-7" />
                    </svg>
                    <span>{{ todoCountOf(project) }}</span>
                  </span>
                  <span class="ntc-proj-row-path" :title="shownPathOf(project)">
                    {{ shownPathOf(project) }}
                  </span>
                  <svg v-if="isCurrent(project)" class="ntc-check-icon" viewBox="0 0 16 16" aria-hidden="true">
                    <path d="M2.5 8.5 6 12 13.5 4.5" />
                  </svg>
                </button>
                <button
                  v-if="canPin"
                  type="button"
                  class="ntc-pin-btn"
                  :class="{ pinned: project.pinned }"
                  :disabled="isPinning(project.path)"
                  :aria-label="pinActionLabel(project)"
                  :aria-pressed="project.pinned"
                  :title="pinActionLabel(project)"
                  :data-pin-path="project.path"
                  @focus="kbdPath = project.path"
                  @click.stop="togglePin(project)"
                >
                  <svg viewBox="0 0 24 24" aria-hidden="true">
                    <path d="m12 3 2.7 5.5 6.1.9-4.4 4.3 1 6.1L12 17l-5.4 2.8 1-6.1-4.4-4.3 6.1-.9Z" />
                  </svg>
                </button>
                <span v-else-if="project.pinned" class="ntc-pin-static" aria-hidden="true">
                  <svg class="ntc-star" viewBox="0 0 24 24">
                    <path d="m12 3 2.7 5.5 6.1.9-4.4 4.3 1 6.1L12 17l-5.4 2.8 1-6.1-4.4-4.3 6.1-.9Z" />
                  </svg>
                </span>
              </div>
            </div>
          </div>
        </template>
      </div>
    </div>
  </div>
</template>
