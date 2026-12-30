<script setup lang="ts">
// 完整会话视图（spec gui-agent-console C14）：进入定位最新、每页 200 条向上分页
// （滚动位置锚定）、AskHuman 结构化问答卡（多问题 Q1/Qn 子块、长 message 折叠）。
// 本组件自身是滚动容器（占满详情区正文）。
import { computed, nextTick, onBeforeUnmount, ref, shallowRef, watch } from "vue";
import { useI18n } from "vue-i18n";
import MarkdownContent from "../../components/MarkdownContent.vue";
import { consoleTranscript } from "../../lib/ipc";
import type { RemoteTranscriptPage } from "../../lib/desktopV7";
import type { TranscriptEventJson } from "../../lib/types";

const { t } = useI18n();

const props = defineProps<{
  kind: string;
  sessionId: string;
  hostId?: string;
  agentKey?: string;
  fetchRemote?: (cursor: string | null, generation: number) => Promise<RemoteTranscriptPage>;
}>();

const events = shallowRef<TranscriptEventJson[]>([]);
// Remote cursors have no absolute index. Count backwards from the first page into negative keys.
const start = ref(0);
const total = ref(0);
const truncatedHead = ref(false);
const remoteCursor = ref<string | null>(null);
const loading = ref(false);
const opening = computed(() => loading.value && !events.value.length);
const error = ref("");
const root = ref<HTMLElement | null>(null);
let stickToBottom = true;
let loadGeneration = 0;

// 长 message 折叠：按事件绝对下标记录展开态。
const expanded = ref<Set<number>>(new Set());

function isLongAsk(text: string): boolean {
  return text.length > 220;
}

function toggleExpand(key: number): void {
  const next = new Set(expanded.value);
  if (next.has(key)) next.delete(key);
  else next.add(key);
  expanded.value = next;
}

async function loadLatest(): Promise<void> {
  const gen = ++loadGeneration;
  loading.value = true;
  error.value = "";
  remoteCursor.value = null;
  events.value = [];
  expanded.value.clear();
  start.value = total.value = 0;
  truncatedHead.value = false;
  prependDistance = null;
  readingAnchor = null;
  changes.clear();
  stickToBottom = true;
  try {
    if (props.hostId && props.hostId !== "local" && props.fetchRemote) {
      const page = await props.fetchRemote(null, gen);
      if (gen !== loadGeneration) return;
      if (page.error) {
        error.value = page.error;
        return;
      }
      events.value = page.events;
      total.value = page.events.length;
      remoteCursor.value = page.nextCursor ?? null;
    } else {
      const page = await consoleTranscript(props.kind, props.sessionId, null);
      if (gen !== loadGeneration) return;
      events.value = page.events;
      start.value = page.start;
      total.value = page.total;
      truncatedHead.value = page.truncatedHead;
    }
    scheduleScroll();
  } catch (err) {
    if (gen === loadGeneration) error.value = String(err);
  } finally {
    if (gen === loadGeneration) loading.value = false;
  }
}

async function loadOlder(): Promise<void> {
  const isRemote = !!(props.hostId && props.hostId !== "local" && props.fetchRemote);
  if (loading.value) return;
  if (!isRemote && start.value === 0) return;
  if (isRemote && !remoteCursor.value) return;
  const gen = loadGeneration;
  loading.value = true;
  try {
    let older: TranscriptEventJson[];
    if (isRemote && props.fetchRemote) {
      const page = await props.fetchRemote(remoteCursor.value, gen);
      if (gen !== loadGeneration) return;
      if (page.error) {
        error.value = page.error;
        return;
      }
      older = page.events;
      start.value -= older.length;
      total.value += older.length;
      remoteCursor.value = page.nextCursor ?? null;
    } else {
      const page = await consoleTranscript(props.kind, props.sessionId, start.value);
      if (gen !== loadGeneration) return;
      older = page.events;
      start.value = page.start;
      total.value = page.total;
      truncatedHead.value = page.truncatedHead;
    }
    // Read the anchor when the page arrives: the reader can scroll during the request.
    const el = root.value;
    if (el) prependDistance = el.scrollHeight - el.scrollTop;
    events.value = [...older, ...events.value];
    scheduleScroll();
  } catch (err) {
    if (gen === loadGeneration) error.value = String(err);
  } finally {
    if (gen === loadGeneration) loading.value = false;
  }
}

function clockTime(secs?: number | null, label?: string | null): string {
  if (label) return label;
  if (!secs) return "";
  const d = new Date(secs * 1000);
  const p = (n: number) => String(n).padStart(2, "0");
  return `${p(d.getHours())}:${p(d.getMinutes())}:${p(d.getSeconds())}`;
}

function thinkingSnippet(text: string): string {
  const one = [...text].slice(0, 120).join("");
  return one.length < text.length ? `${one}…` : one;
}

let prependDistance: number | null = null;
let readingAnchor: { row: Element; offset: number } | null = null;
const list = ref<HTMLElement | null>(null);
let scrollQueued = false;
const changes = new Map<HTMLElement, number>();

// Markdown announces a resize after layout. Remember the first visible row while scrolling,
// before an image above it can grow across the viewport edge.
function captureReadingAnchor(el: HTMLElement) {
  const rows = list.value?.children;
  if (!rows?.length) return null;
  const top = el.getBoundingClientRect().top;
  let lo = 0;
  let hi = rows.length;
  while (lo < hi) {
    const mid = (lo + hi) >>> 1;
    if (rows[mid].getBoundingClientRect().bottom <= top) lo = mid + 1;
    else hi = mid;
  }
  const row = rows[lo];
  if (!row) return null;
  const offset = row.getBoundingClientRect().top - top;
  return offset < el.clientHeight ? { row, offset } : null;
}

function onScroll(): void {
  const element = root.value;
  if (!element) return;
  stickToBottom = element.scrollHeight - element.scrollTop - element.clientHeight < 80;
  readingAnchor = stickToBottom ? null : captureReadingAnchor(element);
}

function scheduleScroll(): void {
  if (scrollQueued) return;
  scrollQueued = true;
  // Markdown hydrates on nextTick. Include those child updates in the same pre-paint adjustment.
  void nextTick(() => queueMicrotask(flushScroll));
}

function flushScroll(): void {
  scrollQueued = false;
  const el = root.value;
  if (!el) return;
  if (prependDistance !== null) {
    el.scrollTop = el.scrollHeight - prependDistance;
    prependDistance = null;
  } else if (stickToBottom) {
    el.scrollTop = el.scrollHeight;
  } else if (readingAnchor) {
    const offset = readingAnchor.row.getBoundingClientRect().top - el.getBoundingClientRect().top;
    if (offset !== readingAnchor.offset) el.scrollTop += offset - readingAnchor.offset;
  } else if (changes.size) {
    const top = el.getBoundingClientRect().top;
    let offset = 0;
    for (const [child, delta] of changes) {
      if (child.getBoundingClientRect().bottom - Math.max(0, delta) <= top) offset += delta;
    }
    if (offset) el.scrollTop += offset;
  }
  changes.clear();
}

function onMarkdownUpdated(event: Event): void {
  if (prependDistance !== null) return;
  if (!stickToBottom && !readingAnchor) {
    const delta = (event as CustomEvent<{ heightDelta?: number }>).detail?.heightDelta;
    const child = event.target as HTMLElement;
    if (!delta) return;
    changes.set(child, (changes.get(child) ?? 0) + delta);
  }
  scheduleScroll();
}

watch([() => props.hostId, () => props.kind, () => props.sessionId, () => props.agentKey], loadLatest, { immediate: true });
onBeforeUnmount(() => { loadGeneration++; });
</script>

<template>
  <div
    ref="root"
    class="tx-root"
    :class="{ 'ws-place': opening }"
    :aria-busy="loading"
    @scroll.passive="onScroll"
    @markdown-content-updated="onMarkdownUpdated"
  >
    <span v-if="opening" class="ws-spinner" />
    <div v-else-if="!error" class="tx-bar">
      <span class="tx-count">{{
        t("console.tx.loaded", { loaded: events.length, total })
      }}</span>
    </div>

    <div v-if="error" class="tx-error">{{ t("console.tx.error") }} · {{ error }}</div>

    <div v-if="!opening" class="tx-top">
      <button v-if="start > 0" class="load-btn" :disabled="loading" @click="loadOlder">
        {{ t("console.tx.loadOlder", { n: Math.min(200, start), r: start }) }}
      </button>
      <button v-else-if="remoteCursor" class="load-btn" :disabled="loading" @click="loadOlder">
        {{ t("console.tx.loadOlder", { n: 50, r: 50 }) }}
      </button>
      <span v-else-if="truncatedHead" class="tx-begin">{{ t("console.tx.truncated") }}</span>
      <span v-else-if="!loading && events.length" class="tx-begin">{{ t("console.tx.begin") }}</span>
      <span v-if="loading" class="tx-begin">{{ t("console.tx.loading") }}</span>
    </div>

    <div v-if="events.length" ref="list" class="tx-list">
      <template v-for="(e, i) in events" :key="start + i">
        <div v-if="e.type === 'user'" class="tx-user">
          <div class="tx-user-head">
            <span class="tx-role">{{ t("console.tx.you") }}</span>
            <span class="tx-time">{{ clockTime(e.at, e.atLabel) }}</span>
          </div>
          <div class="tx-user-text">{{ e.text }}</div>
        </div>

        <MarkdownContent
          v-else-if="e.type === 'assistant'"
          class="tx-assistant"
          :source="e.text"
          :remote="!!hostId && hostId !== 'local'"
          :host-id="hostId ?? null"
          lazy-mermaid
        />

        <div v-else-if="e.type === 'thinking'" class="tx-thinking">
          {{ thinkingSnippet(e.text) }}
        </div>

        <div v-else-if="e.type === 'ask'" class="tx-ask">
          <div class="tx-ask-head">
            <span class="tx-ask-badge">🙋 AskHuman</span>
            <span class="tx-time">{{ clockTime(e.at, e.atLabel) }}</span>
          </div>
          <div v-if="e.message" class="tx-ask-qtext">
            <MarkdownContent
              class="ask-md"
              :class="{ clamped: isLongAsk(e.message) && !expanded.has(start + i) }"
              :source="e.message"
              :remote="!!hostId && hostId !== 'local'"
              :host-id="hostId ?? null"
              lazy-mermaid
            />
            <button v-if="isLongAsk(e.message)" class="ask-expand" @click="toggleExpand(start + i)">
              {{ expanded.has(start + i) ? t("console.tx.collapse") : t("console.tx.expand") }}
            </button>
          </div>
          <template v-for="(qa, qi) in e.questions" :key="qi">
            <div v-if="qa.text || e.kind === 'whatsNext'" class="tx-ask-sub">
              <div class="tx-ask-subq">
                <span v-if="e.kind !== 'whatsNext'" class="tx-ask-qn">Q{{ qi + 1 }}</span>
                <span>{{ qa.text || t("console.tx.whatsNextQuestion") }}</span>
              </div>
              <div v-if="qa.answer" class="tx-ask-a">
                <span class="tx-role">{{ t("console.tx.you") }}</span>
                <span class="tx-ask-atext">{{ qa.answer }}</span>
              </div>
              <div v-else class="tx-ask-a pending-a">{{ t("console.tx.unanswered") }}</div>
            </div>
            <template v-else>
              <div v-if="qa.answer" class="tx-ask-a bordered">
                <span class="tx-role">{{ t("console.tx.you") }}</span>
                <span class="tx-ask-atext">{{ qa.answer }}</span>
              </div>
              <div v-else class="tx-ask-a pending-a bordered">{{ t("console.tx.unanswered") }}</div>
            </template>
          </template>
        </div>

        <div v-else-if="e.type === 'tool'" class="tx-step">
          <span class="step-dot" :class="e.isError ? 'failed' : 'done'" />
          <span class="step-label">{{ e.label }}</span>
          <span v-if="e.object" class="step-obj">{{ e.object }}</span>
        </div>

        <div v-else class="tx-meta">{{ e.text }}</div>
      </template>
    </div>
  </div>
</template>

<style scoped>
.tx-root {
  flex: 1 1 auto;
  min-height: 0;
  overflow-y: auto;
  overflow-anchor: none;
  padding: 0 var(--ws-gutter, 23px) 18px;
  background: var(--ws-paper);
}
.tx-root.ws-place {
  padding: 0;
}
.tx-root::-webkit-scrollbar {
  width: var(--ws-scrollbar, 11px);
  background: transparent;
}
.tx-root::-webkit-scrollbar-track {
  background: transparent;
  margin-block: 6px;
}
.tx-root::-webkit-scrollbar-thumb {
  min-height: 28px;
  border: 3px solid transparent;
  border-radius: 10px;
  background: color-mix(in srgb, var(--text-primary) 36%, transparent) padding-box;
}
.tx-bar {
  padding: 4px 0 8px;
}
.tx-count {
  font-size: 11.5px;
  color: var(--text-tertiary);
}
.tx-error {
  font-size: 12px;
  color: var(--accent-red, #ff453a);
  padding: 4px 0 8px;
}
.tx-top {
  display: flex;
  justify-content: center;
  padding: 2px 0 12px;
}
.load-btn {
  appearance: none;
  border: 0;
  background: var(--ws-hover);
  color: var(--text-primary);
  font-size: 11.5px;
  font-weight: 560;
  padding: 4px 13px;
  border-radius: 999px;
  cursor: pointer;
}
.load-btn:hover:not(:disabled) {
  background: var(--ws-selected);
}
.load-btn:disabled {
  opacity: 0.5;
  cursor: default;
}
.tx-begin {
  font-size: 11px;
  color: var(--text-tertiary);
}
.tx-list {
  display: flex;
  flex-direction: column;
  gap: 8px;
}
.tx-user {
  margin: 8px 0 3px;
  padding: 9px 12px;
  border-radius: var(--ws-radius);
  background: color-mix(in srgb, var(--accent) 9%, var(--ws-paper));
}
.tx-user-head {
  display: flex;
  align-items: baseline;
  gap: 8px;
  margin-bottom: 2px;
}
.tx-role {
  font-size: 10.5px;
  font-weight: 700;
  color: var(--accent);
}
.tx-time {
  font-size: 10.5px;
  color: var(--text-tertiary);
}
.tx-user-text {
  font-size: 13px;
  white-space: pre-wrap;
  word-break: break-word;
}
.tx-assistant {
  font-size: 13px;
  margin: 2px 0;
}
.tx-thinking {
  font-size: 12px;
  font-style: italic;
  color: var(--text-tertiary);
}
.tx-ask {
  margin: 8px 0 3px;
  border-radius: var(--ws-radius);
  background: var(--ws-group);
  box-shadow: var(--ws-depth);
  overflow: hidden;
}
.tx-ask-head {
  display: flex;
  align-items: baseline;
  justify-content: space-between;
  gap: 8px;
  padding: 8px 12px 0;
}
.tx-ask-badge {
  font-size: 10.5px;
  font-weight: 700;
  color: var(--accent);
}
.tx-ask-qtext {
  padding: 3px 12px 9px;
  font-size: 13px;
}
.ask-md {
  font-size: 13px;
}
.ask-md.clamped {
  display: -webkit-box;
  -webkit-line-clamp: 4;
  -webkit-box-orient: vertical;
  overflow: hidden;
}
.ask-expand {
  appearance: none;
  border: none;
  background: transparent;
  color: var(--accent);
  font-size: 11.5px;
  font-weight: 600;
  padding: 3px 0 0;
  cursor: pointer;
}
.tx-ask-sub {
  box-shadow: inset 0 var(--hairline) 0 var(--ws-rule);
}
.tx-ask-subq {
  display: flex;
  align-items: baseline;
  gap: 7px;
  padding: 8px 12px 5px;
  font-size: 13px;
  font-weight: 500;
}
.tx-ask-qn {
  flex: 0 0 auto;
  padding: 0 6px;
  border-radius: 5px;
  font-size: 10.5px;
  font-weight: 700;
  background: color-mix(in srgb, var(--accent) 14%, transparent);
  color: var(--accent);
}
.tx-ask-a {
  display: flex;
  align-items: baseline;
  gap: 8px;
  padding: 7px 12px 9px;
  background: color-mix(in srgb, var(--accent) 8%, transparent);
}
.tx-ask-a.bordered {
  box-shadow: inset 0 var(--hairline) 0 var(--ws-rule);
}
.tx-ask-atext {
  font-size: 13px;
  white-space: pre-wrap;
  word-break: break-word;
}
.tx-ask-a.pending-a {
  font-size: 12px;
  color: var(--text-tertiary);
}
.tx-step {
  display: flex;
  align-items: center;
  gap: 9px;
  font-size: 12.5px;
  line-height: 18px;
}
.step-dot {
  flex: 0 0 auto;
  width: 7px;
  height: 7px;
  border-radius: 50%;
}
.step-dot.done {
  background: var(--text-tertiary);
  opacity: 0.7;
}
.step-dot.failed {
  background: var(--accent-red, #ff453a);
}
.step-label {
  flex: none;
  font-weight: 560;
}
.step-obj {
  min-width: 0;
  font-family: var(--font-mono);
  font-size: 11.5px;
  color: var(--text-secondary);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.tx-meta {
  font-size: 11.5px;
  font-style: italic;
  color: var(--text-tertiary);
}
</style>
