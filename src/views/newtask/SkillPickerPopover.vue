<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref, watch, type CSSProperties } from "vue";
import { useI18n } from "vue-i18n";
import type { SkillScope, TaskSkillItem } from "../../lib/types";
import { MAX_TASK_SKILLS } from "./useTaskSkills";

const props = defineProps<{
  anchor: HTMLElement;
  listId: string;
  inlineQuery?: string;
  catalog: TaskSkillItem[];
  selectedSkills: string[];
  loading: boolean;
  failed: boolean;
  truncated: boolean;
}>();

const emit = defineEmits<{
  select: [name: string];
  refresh: [];
  dismiss: [restoreFocus: boolean];
}>();

const { t } = useI18n();
const panel = ref<HTMLElement>();
const searchInput = ref<HTMLInputElement>();
const search = ref("");
const highlightedIndex = ref(0);
const position = ref<CSSProperties>();
const scopes: SkillScope[] = ["project", "user", "plugin", "builtin"];
const atLimit = computed(() => props.selectedSkills.length >= MAX_TASK_SKILLS);
const query = computed(() => (props.inlineQuery ?? search.value).trim().toLowerCase());
const groups = computed(() => {
  const matches = props.catalog
    .filter((item) => item.name.toLowerCase().includes(query.value)
      || item.displayName?.toLowerCase().includes(query.value)
      || item.description?.toLowerCase().includes(query.value))
    .sort((a, b) => a.name.toLowerCase().localeCompare(b.name.toLowerCase()));
  let index = 0;
  return scopes.map((scope) => ({
    scope,
    rows: matches.filter((item) => item.scope === scope).map((item) => ({ item, index: index++ })),
  })).filter((group) => group.rows.length);
});
const matches = computed(() => groups.value.flatMap((group) => group.rows.map(({ item }) => item)));
const optionId = (index: number) => `${props.listId}-option-${index}`;
const activeOptionId = computed(() => matches.value.length ? optionId(highlightedIndex.value) : undefined);
watch(matches, () => { highlightedIndex.value = 0; });
watch(activeOptionId, (id) => {
  if (id) document.getElementById(id)?.scrollIntoView({ block: "nearest" });
}, { flush: "post" });

function isDisabled(name: string): boolean {
  return atLimit.value && !props.selectedSkills.includes(name);
}

function pick(name: string) {
  if (!isDisabled(name)) emit("select", name);
}

function handleKeydown(event: KeyboardEvent): boolean {
  if (event.isComposing || event.keyCode === 229) return false;
  const count = matches.value.length;
  switch (event.key) {
    case "ArrowDown":
    case "ArrowUp":
      event.preventDefault();
      if (count) {
        const step = event.key === "ArrowDown" ? 1 : -1;
        highlightedIndex.value = (highlightedIndex.value + step + count) % count;
      }
      return true;
    case "Enter":
    case "Tab": {
      if (event.key === "Tab" && props.inlineQuery === undefined) return false;
      event.preventDefault();
      const item = matches.value[highlightedIndex.value];
      if (item) pick(item.name);
      return true;
    }
    case "Escape":
      event.preventDefault();
      event.stopPropagation();
      emit("dismiss", true);
      return true;
    default:
      return false;
  }
}

defineExpose({ handleKeydown, activeOptionId });

function updatePosition() {
  const rect = props.anchor.getBoundingClientRect();
  const gap = 6;
  const margin = 8;
  const height = 300;
  const width = Math.min(340, window.innerWidth - margin * 2);
  const above = Math.max(0, Math.min(window.innerHeight - margin, rect.top - gap) - margin);
  const below = Math.max(0, window.innerHeight - margin - Math.max(margin, rect.bottom + gap));
  const openAbove = below < height && above > below;
  position.value = {
    left: `${Math.max(margin, Math.min(rect.left, window.innerWidth - width - margin))}px`,
    ...(openAbove
      ? { bottom: `${Math.max(margin, window.innerHeight - rect.top + gap)}px` }
      : { top: `${Math.max(margin, rect.bottom + gap)}px` }),
    width: `${width}px`,
    maxHeight: `${Math.min(height, openAbove ? above : below)}px`,
  };
}

function dismissOutside(event: Event) {
  const target = event.target as Node;
  if (!panel.value?.contains(target) && !props.anchor.contains(target)) emit("dismiss", false);
}

onMounted(() => {
  updatePosition();
  searchInput.value?.focus({ preventScroll: true });
  window.addEventListener("resize", updatePosition);
  window.addEventListener("scroll", updatePosition, true);
  document.addEventListener("pointerdown", dismissOutside);
  document.addEventListener("focusin", dismissOutside);
});

onBeforeUnmount(() => {
  window.removeEventListener("resize", updatePosition);
  window.removeEventListener("scroll", updatePosition, true);
  document.removeEventListener("pointerdown", dismissOutside);
  document.removeEventListener("focusin", dismissOutside);
});
</script>

<template>
  <Teleport to="body">
    <div ref="panel" class="skill-picker" :style="position" @keydown.esc="handleKeydown">
      <div class="skill-picker-header">
        <input
          v-if="inlineQuery === undefined"
          ref="searchInput"
          v-model="search"
          type="search"
          role="combobox"
          aria-expanded="true"
          :aria-controls="listId"
          :aria-activedescendant="activeOptionId"
          :aria-label="t('newTask.skills.search')"
          :placeholder="t('newTask.skills.search')"
          @keydown="handleKeydown"
        />
        <span v-else class="skill-picker-title">{{ t("newTask.skills.title") }}</span>
        <button type="button" class="skill-refresh" @mousedown.prevent @click="emit('refresh')">
          {{ t("newTask.skills.refresh") }}
        </button>
      </div>
      <div
        :id="listId"
        class="skill-picker-list"
        role="listbox"
        aria-multiselectable="true"
        :aria-label="t('newTask.skills.title')"
        :aria-busy="loading"
      >
        <div v-for="group in groups" :key="group.scope" role="group" :aria-labelledby="`${listId}-${group.scope}`">
          <p :id="`${listId}-${group.scope}`" class="skill-scope">{{ t(`newTask.skills.scope.${group.scope}`) }}</p>
          <button
            v-for="{ item, index } in group.rows"
            :id="optionId(index)"
            :key="item.name"
            type="button"
            role="option"
            tabindex="-1"
            class="skill-option"
            :class="{ highlighted: index === highlightedIndex }"
            :aria-selected="selectedSkills.includes(item.name)"
            :disabled="isDisabled(item.name)"
            @mousedown.prevent
            @click="pick(item.name)"
          >
            <span class="skill-option-main">
              <span class="skill-name">/{{ item.name }}</span>
              <span v-if="item.displayName" class="skill-display-name">{{ item.displayName }}</span>
              <span v-if="item.scope === 'builtin'" class="skill-builtin">{{ t("newTask.skills.builtinBadge") }}</span>
            </span>
            <span v-if="item.description" class="skill-description" :title="item.description">{{ item.description }}</span>
            <span v-if="selectedSkills.includes(item.name)" class="skill-check" aria-hidden="true">✓</span>
          </button>
        </div>
      </div>
      <p v-if="loading" class="skill-picker-note" role="status">{{ t("newTask.skills.loading") }}</p>
      <p v-else-if="failed" class="skill-picker-note" role="status">{{ t("newTask.skills.failed") }}</p>
      <p v-else-if="!matches.length" class="skill-picker-note" role="status">
        {{ t(query ? "newTask.skills.noMatches" : "newTask.skills.empty") }}
      </p>
      <p v-if="atLimit" class="skill-picker-note">{{ t("newTask.skills.limit", { n: MAX_TASK_SKILLS }) }}</p>
      <p v-if="truncated" class="skill-picker-note">{{ t("newTask.skills.truncated") }}</p>
    </div>
  </Teleport>
</template>

<style scoped>
.skill-picker {
  position: fixed;
  z-index: 100;
  display: flex;
  flex-direction: column;
  box-sizing: border-box;
  overflow: auto;
  border: var(--hairline) solid var(--control-border);
  border-radius: var(--radius-md);
  background: var(--surface-overlay);
  color: var(--text-primary);
  box-shadow: 0 6px 24px rgb(0 0 0 / 20%);
  font-size: 12px;
}
.skill-picker-header {
  display: flex;
  align-items: center;
  gap: var(--space-2);
  padding: var(--space-2);
  border-bottom: var(--hairline) solid var(--border);
}
.skill-picker-header input {
  flex: 1;
  min-width: 0;
  padding: 4px 6px;
  border: var(--hairline) solid var(--control-border);
  border-radius: var(--radius-sm);
  background: var(--control-bg);
  color: inherit;
  font: inherit;
}
.skill-picker-header input:focus {
  outline: none;
  box-shadow: var(--focus-ring);
}
.skill-picker-title { flex: 1; font-weight: 600; }
.skill-refresh {
  padding: 4px 6px;
  border: 0;
  border-radius: var(--radius-sm);
  background: transparent;
  color: var(--text-secondary);
  font: inherit;
  cursor: pointer;
}
.skill-refresh:hover { background: var(--control-hover-bg); }
.skill-picker-list {
  min-height: 0;
  overflow-y: auto;
  overscroll-behavior: contain;
  padding: 0 var(--space-1);
}
.skill-scope {
  margin: 6px var(--space-2) 2px;
  color: var(--text-secondary);
  font-size: 11px;
  font-weight: 600;
}
.skill-option {
  position: relative;
  display: flex;
  flex-direction: column;
  gap: 2px;
  width: 100%;
  padding: 5px 28px 5px var(--space-2);
  border: 0;
  border-radius: var(--radius-sm);
  background: transparent;
  color: inherit;
  font: inherit;
  text-align: left;
  cursor: pointer;
}
.skill-option:last-child { margin-bottom: var(--space-1); }
.skill-option.highlighted { background: color-mix(in srgb, var(--accent) 16%, transparent); }
.skill-option:hover { background: color-mix(in srgb, var(--accent) 23%, transparent); }
.skill-option:disabled { opacity: 0.5; cursor: default; }
.skill-option-main {
  display: flex;
  align-items: baseline;
  gap: var(--space-1);
  max-width: 100%;
}
.skill-name, .skill-display-name, .skill-description {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.skill-name { font-weight: 600; }
.skill-display-name, .skill-description { color: var(--text-secondary); font-size: 11px; }
.skill-builtin {
  flex: none;
  padding: 1px 5px;
  border-radius: var(--radius-sm);
  background: var(--card-bg);
  color: var(--text-secondary);
  font-size: 10px;
}
.skill-check { position: absolute; right: var(--space-2); top: 5px; color: var(--accent); }
.skill-picker-note {
  margin: 0;
  padding: 5px var(--space-2);
  color: var(--text-secondary);
  font-size: 11px;
}
</style>
