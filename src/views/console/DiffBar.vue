<script setup lang="ts">
// 项目未暂存变更状态条（spec gui-agent-console C15/C16）：输入框上方细条，展开为文件列表，
// 单文件再展开 hunk 视图；单文件暂存直接执行、「全部暂存」行内二次确认。
// 刷新时机（C16）：项目变化 / 展开面板 / 帧含编辑步（父级防抖后 bump editTick）/ 窗口重获焦点；
// The backend shares a single Git lock. Coalesce refreshes behind the current operation.
import { computed, onBeforeUnmount, onMounted, ref, shallowRef, watch } from "vue";
import { useI18n } from "vue-i18n";
import { consoleDiffFile, consoleDiffStat, consoleStage } from "../../lib/ipc";
import type { DiffFileStat, DiffFileView } from "../../lib/types";

const { t } = useI18n();

const props = defineProps<{
  /** 项目内目录（会话 cwd；后端映射 git 根）。 */
  project: string;
  /** 帧含编辑/写入步时父级递增（已防抖）。 */
  editTick: number;
}>();

const result = shallowRef<{ project: string; files: DiffFileStat[] } | null>(null);
const files = computed(() => result.value?.project === props.project ? result.value.files : []);
const switching = ref(false);
const staging = ref(false);
const canStage = computed(() => result.value?.project === props.project && !staging.value);
const open = ref(false);
const openFile = shallowRef<{ path: string; hunks?: DiffFileView } | null>(null);
const hunks = computed(() => openFile.value?.hunks);
const confirmAll = ref(false);
let generation = 0;
let queued: { project: string; generation: number } | null = null;
let active = 0;

const totals = computed(() => {
  let adds = 0;
  let dels = 0;
  let added = 0;
  for (const f of files.value) {
    adds += f.adds;
    dels += f.dels;
    if (f.kind === "A") added += 1;
  }
  return { files: files.value.length, adds, dels, added };
});

function refresh(): void {
  queued = props.project ? { project: props.project, generation } : null;
  void runQueued();
}

async function runQueued(): Promise<void> {
  if (active || !queued) return;
  const request = queued;
  queued = null;
  active++;
  const current = () => request.generation === generation && request.project === props.project;
  try {
    const page = await consoleDiffStat(request.project);
    if (!current()) return;
    result.value = { project: request.project, files: page.files };
    if (openFile.value && !page.files.some((f) => f.path === openFile.value?.path)) {
      openFile.value = null;
    }
  } catch (err) {
    if (current() && String(err) !== "busy") result.value = null;
  } finally {
    if (current()) switching.value = false;
    active--;
    void runQueued();
  }
}

async function toggleFile(path: string): Promise<void> {
  if (openFile.value?.path === path) {
    openFile.value = null;
    return;
  }
  const file = { path };
  openFile.value = file;
  active++;
  try {
    const view = await consoleDiffFile(props.project, path);
    if (openFile.value === file) openFile.value = { path, hunks: view };
  } catch {
    if (openFile.value === file) openFile.value = null;
  } finally {
    active--;
    void runQueued();
  }
}

async function stage(paths: string[]): Promise<void> {
  if (!canStage.value) return;
  const project = props.project;
  confirmAll.value = false;
  staging.value = true;
  active++;
  try {
    await consoleStage(project, paths);
  } catch (err) {
    console.warn("stage failed", err);
  } finally {
    staging.value = false;
    active--;
    if (project === props.project && result.value) refresh();
    else void runQueued();
  }
}

function onToggleOpen(): void {
  open.value = !open.value;
  if (open.value) refresh();
}

watch(
  [() => props.project, () => props.editTick],
  ([project], [previous]) => {
    if (project !== previous) {
      generation++;
      // Keep the row's space while replacing a visible project, without exposing its counts or paths.
      switching.value = !!project && (active > 0 || !!result.value?.files.length);
      result.value = null;
      open.value = false;
      openFile.value = null;
      confirmAll.value = false;
    }
    refresh();
  }
);

onMounted(() => {
  window.addEventListener("focus", refresh);
  refresh();
});

onBeforeUnmount(() => {
  window.removeEventListener("focus", refresh);
  generation++;
  queued = null;
  result.value = null;
  openFile.value = null;
});
</script>

<template>
  <div v-if="files.length || switching" class="diffbar" :aria-busy="switching">
    <div class="diffbar-row">
      <button class="diffbar-head" :disabled="switching" @click="onToggleOpen">
        <svg class="chevron" :class="{ closed: !open }" viewBox="0 0 12 12">
          <path d="M4 2.5 L8 6 L4 9.5" fill="none" stroke="currentColor" stroke-width="1.6"
            stroke-linecap="round" stroke-linejoin="round" />
        </svg>
        <span class="diffbar-title">{{ t("console.diff.title") }}</span>
        <span v-if="switching">{{ t("console.tx.loading") }}</span>
        <template v-else>
          <span class="diffbar-stat">
            {{ t("console.diff.files", { n: totals.files }) }}<template v-if="totals.added">{{ t("console.diff.added", { n: totals.added }) }}</template>
          </span>
          <span class="d-adds">+{{ totals.adds }}</span>
          <span class="d-dels">−{{ totals.dels }}</span>
        </template>
      </button>
      <template v-if="confirmAll">
        <span class="stage-confirm-text">{{ t("console.diff.stageAllConfirm", { n: totals.files }) }}</span>
        <button class="btn sm" @click="confirmAll = false">{{ t("agents.confirmCancel") }}</button>
        <button class="btn sm primary" :disabled="!canStage" @click="stage(files.map((f) => f.path))">
          {{ t("console.diff.confirm") }}
        </button>
      </template>
      <button v-else class="btn sm" :disabled="!canStage" @click="confirmAll = true">
        {{ t("console.diff.stageAll") }}
      </button>
    </div>
    <div v-if="open" class="diff-panel">
      <div v-for="f in files" :key="f.path" class="diff-file">
        <div class="diff-file-row">
          <button class="diff-file-main" @click="toggleFile(f.path)">
            <span class="fkind" :class="f.kind">{{ f.kind }}</span>
            <span class="fpath">{{ f.path }}</span>
            <span class="d-adds">+{{ f.adds }}</span>
            <span class="d-dels">−{{ f.dels }}</span>
          </button>
          <button class="btn sm" :disabled="!canStage" @click="stage([f.path])">{{ t("console.diff.stage") }}</button>
        </div>
        <div v-if="openFile?.path === f.path" class="hunks">
          <div v-if="!hunks" class="hunk-loading">{{ t("console.tx.loading") }}</div>
          <template v-else>
            <div v-if="hunks.skipped" class="hunk-skip">{{ hunks.skipReason || t("console.diff.skipped") }}</div>
            <template v-for="(ln, li) in hunks.lines" :key="li">
              <div v-if="ln.kind === 'header'" class="hunk-header mono">{{ ln.text }}</div>
              <div v-else class="dline mono" :class="ln.kind">
                <span class="dsign">{{ ln.kind === "add" ? "+" : ln.kind === "del" ? "−" : " " }}</span>{{ ln.text }}
              </div>
            </template>
          </template>
        </div>
      </div>
    </div>
  </div>
</template>

<style scoped>
/* The changes of the project are one quiet line above the box one writes in; opened, they sit on the fill of a hover. */
.diffbar {
  flex: 0 0 auto;
  margin: 0 var(--ws-gutter) 4px;
}
.diffbar-row {
  display: flex;
  align-items: center;
  gap: 8px;
}
.diffbar-head {
  flex: 1 1 auto;
  min-width: 0;
  display: flex;
  align-items: center;
  gap: 7px;
  border: none;
  background: transparent;
  padding: 5px 8px;
  border-radius: 7px;
  font-size: 12px;
  color: var(--text-secondary);
  cursor: pointer;
  text-align: left;
}
.diffbar-head:hover {
  background: var(--ws-hover);
}
.diffbar-title {
  font-weight: 500;
}
.chevron {
  flex: 0 0 auto;
  width: 11px;
  height: 11px;
  transform: rotate(90deg);
  transition: transform 0.15s ease;
}
.chevron.closed {
  transform: rotate(0deg);
}
.d-adds {
  color: var(--accent-green);
  font-weight: 600;
  font-variant-numeric: tabular-nums;
}
.d-dels {
  color: #ff453a;
  font-weight: 600;
  font-variant-numeric: tabular-nums;
}
.stage-confirm-text {
  font-size: 11.5px;
  color: var(--text-primary);
  white-space: nowrap;
}
.btn {
  appearance: none;
  border: 0;
  background: transparent;
  color: var(--text-secondary);
  font-size: 12px;
  font-weight: 560;
  padding: 0 11px;
  height: 26px;
  border-radius: 7px;
  cursor: pointer;
}
.btn:disabled, .diffbar-head:disabled {
  opacity: 0.6;
  cursor: default;
}
.btn:hover:not(:disabled) {
  background: var(--ws-hover);
  color: var(--text-primary);
}
.btn.sm {
  font-size: 11.5px;
  height: 24px;
  padding: 0 10px;
}
.btn.primary {
  background: var(--accent);
  color: #fff;
}
.btn.primary:hover {
  background: color-mix(in srgb, var(--accent) 90%, black);
}
.diff-panel {
  /* Opaque, so that the sticky row of a file can hide what scrolls under it. */
  --panel: color-mix(in srgb, var(--text-primary) 6%, var(--ws-paper));
  max-height: 300px;
  overflow-y: auto;
  margin-top: 4px;
  padding: 4px 10px 10px;
  border-radius: var(--ws-radius);
  background: var(--panel);
}
.diff-file-row {
  display: flex;
  align-items: center;
  gap: 8px;
  /* While a long diff scrolls, the file's row stays at the top of the panel, to be clicked to fold it. */
  position: sticky;
  top: 0;
  z-index: 1;
  padding-top: 4px;
  background: var(--panel);
}
.diff-file-main {
  flex: 1 1 auto;
  min-width: 0;
  display: flex;
  align-items: center;
  gap: 8px;
  border: none;
  background: transparent;
  padding: 4px 6px;
  border-radius: 6px;
  cursor: pointer;
  font-size: 12px;
  color: var(--text-primary);
  text-align: left;
}
.diff-file-main:hover {
  background: var(--ws-hover);
}
.fkind {
  flex: 0 0 auto;
  width: 16px;
  height: 16px;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  border-radius: 4px;
  font-size: 10px;
  font-weight: 700;
}
.fkind.M {
  background: color-mix(in srgb, #ff9f0a 18%, transparent);
  color: #c77700;
}
.fkind.A {
  background: color-mix(in srgb, #30d158 18%, transparent);
  color: #248a3d;
}
.fkind.D,
.fkind.B {
  background: color-mix(in srgb, #ff453a 16%, transparent);
  color: #ff453a;
}
.fpath {
  flex: 1 1 auto;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  direction: rtl;
  text-align: left;
}
.hunks {
  margin: 2px 0 8px 30px;
  border: var(--hairline) solid var(--ws-rule);
  border-radius: 7px;
  overflow: hidden;
}
.hunk-loading,
.hunk-skip {
  padding: 5px 10px;
  font-size: 11.5px;
  color: var(--text-tertiary);
}
.hunk-header {
  padding: 3px 10px;
  font-size: 11px;
  color: var(--text-tertiary);
  background: var(--ws-hover);
}
.dline {
  padding: 1px 10px;
  font-size: 11.5px;
  white-space: pre-wrap;
  word-break: break-all;
}
.dline.add {
  background: var(--diff-add-bg);
}
.dline.del {
  background: var(--diff-delete-bg);
}
.dsign {
  display: inline-block;
  width: 12px;
  color: var(--text-tertiary);
}
.mono {
  font-family: var(--font-mono);
}
</style>
