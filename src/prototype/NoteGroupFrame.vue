<script setup lang="ts">
// One popup window for the "grouped notes" prototype. The real PopupView runs inside a fake window and shows the newest
// note of a session as the product does; the real InboxSidebar lists the requests. What the design adds is drawn around
// them: one row for the session's notes, the older notes as cards above the real one, where a reply is typed, and the
// group's one primary action. The scene and the variant come from the URL (see noteGroupMock.ts).
import { computed, onBeforeUnmount, onMounted, shallowRef } from "vue";
import PopupView from "../views/PopupView.vue";
import InboxSidebar from "../views/popup/InboxSidebar.vue";
import MarkdownContent from "../components/MarkdownContent.vue";
import type { PopupInboxRequest } from "../lib/types";
import { ANNOTATION, FIRST_REPLY, NOTES, REPLY_TEXT, readParams, sidebarRequests } from "./noteGroupMock";
import "./replyMenu.css";
import "./noteGroup.css";

const params = readParams();
const scene = params.scene;
const variant = params.variant;
const grouped = scene !== "before";
const mini = scene === "mini";
const SIDEBAR = 252;
const total = NOTES.length;

// Where the reply is typed.
//   ghost:  (the chosen design) every note has its own reply under it, a quiet "↩ 回复这条" until it is used. A reply slot is
//           in one of three states: quiet (ghost), being typed (a field; ⌘↵ in it finishes the reply), or finished (a
//           bubble that waits to be sent). One field is open at a time: the newest note's when the page opens, then the
//           one being typed in; an empty field folds back when another opens. ⌘↵ with no field being typed in sends the page.
//   dock:   one field at the bottom, with a chip naming the note it answers (not chosen).
//   inline: every note has its own field, always open (not chosen).
type Mode = "ghost" | "editing" | "done";
interface Slot { mode: Mode; text: string }
const slots: Slot[] = NOTES.map(() => ({ mode: "ghost", text: "" }));
if (variant === "ghost") {
  if (scene === "page" || scene === "pick") slots[total - 1].mode = "editing";
  if (scene === "editing" || scene === "reply") slots[1] = { mode: "editing", text: REPLY_TEXT };
  if (scene === "done") slots[1] = { mode: "done", text: REPLY_TEXT };
  if (scene === "two") {
    slots[0] = { mode: "done", text: FIRST_REPLY };
    slots[1] = { mode: "done", text: REPLY_TEXT };
  }
}
// The dock and inline variants type against the second note in the `reply` scene.
const target = scene === "reply" || scene === "pick" ? 2 : total;
const typed = scene === "reply";
const picking = scene === "pick" && variant === "dock";
const realOpen = variant === "dock" || variant === "inline" || slots[total - 1].mode === "editing";
// The second note carries an annotation in every scene that shows a reply to it.
const annotated = scene === "reply" || scene === "editing" || scene === "done" || scene === "two";

const replied: number[] = variant === "ghost" ? slots.flatMap((slot, i) => (slot.text ? [i + 1] : [])) : typed ? [target] : [];
// While a reply is being typed, ⌘↵ belongs to that field ("完成 ⌘↵"), so the footer's button gives up its keycap. That is the
// only thing that tells the two keys apart: the page says no sentence about it.
const typing = variant === "ghost" && slots.some((slot) => slot.mode === "editing" && slot.text);

const windowStyle = {
  "--rp-win-w": `${mini ? SIDEBAR : params.width + SIDEBAR + 6}px`,
  "--rp-win-h": mini ? "auto" : `${params.height}px`,
};

const requests = sidebarRequests(grouped);
const isNote = (r: PopupInboxRequest) => (r.kind as string | undefined) === "note";
const asks = requests.filter((r) => !isNote(r));
// A note is counted as a note, grouped or not: the heading says how many are waiting, the list how many rows.
const noteCount = requests.filter(isNote).length + (grouped ? total - 1 : 0);
const groups = computed(() => {
  const byProject = new Map<string, PopupInboxRequest[]>();
  for (const request of requests) {
    const list = byProject.get(request.project) ?? [];
    list.push(request);
    byProject.set(request.project, list);
  }
  return [...byProject].map(([path, list]) => ({ path, requests: list }));
});
const newest = NOTES[total - 1].id;
const visited = new Set(requests.filter((r) => r.requestId !== newest && r.requestId !== "ng-n9").map((r) => r.requestId));
const none = new Set<string>();
const selected = newest;
const siblings = NOTES.slice(0, -1);
const quote = (text: string, n = 16) => text.split("\n")[0].replace(/`/g, "").slice(0, n);

const contentEl = shallowRef<HTMLElement | null>(null);
const stackEl = shallowRef<HTMLElement | null>(null);
const paneEl = shallowRef<HTMLElement | null>(null);
let observer: MutationObserver | undefined;
let filled = false;

function probe() {
  const root = document.querySelector<HTMLElement>(".ng-main .popup-main");
  const content = root?.querySelector<HTMLElement>(".content") ?? null;
  contentEl.value = content;
  if (content && grouped && !stackEl.value) {
    const slot = document.createElement("div");
    slot.className = "ng-stack";
    content.prepend(slot);
    stackEl.value = slot;
  }
  const pane = content?.querySelector<HTMLElement>(".question-pane") ?? null;
  if (pane && !paneEl.value && variant === "dock" && grouped) {
    const slot = document.createElement("div");
    slot.className = "ng-chip-slot";
    pane.prepend(slot);
    paneEl.value = slot;
  }
  // The other variants keep the real field compact, like the drawn ones.
  if (variant !== "dock" && grouped) root?.querySelector(".answer-composer")?.classList.add("is-collapsible");
  const area = root?.querySelector<HTMLTextAreaElement>("textarea");
  if (area && grouped) {
    area.placeholder = variant === "dock" ? (target === total ? "回复这条留言" : `回复第 ${target} 条`) : "回复这条留言";
    if (typed && variant === "dock" && !filled) {
      filled = true;
      area.value = REPLY_TEXT;
      area.dispatchEvent(new Event("input", { bubbles: true }));
    }
  }
  // The Sidebar's row for the session: the tag counts the notes.
  if (grouped) {
    const entry = document.querySelector<HTMLElement>(`.ng-sidebar [data-inbox-row="${newest}"]`)?.closest<HTMLElement>(".inbox-entry");
    if (entry && !entry.dataset.group) {
      entry.dataset.group = String(total);
      const tag = entry.querySelector(".inbox-kind");
      if (tag) tag.textContent = `留言 ×${total}`;
      // The project's count is of requests, like the heading's, so the group's row counts for all its notes.
      const count = entry.closest(".inbox-group")?.querySelector("h2 span");
      if (count) count.textContent = String(Number(count.textContent) + total - 1);
    }
  }
  // The send button names what one click does to the whole group. (When the typed field is a drawn one, the real button is
  // made to say what it would.) While a reply is being typed ⌘↵ belongs to that field, so the button gives up its keycap.
  const send = root?.querySelector<HTMLElement>(".note-send");
  if (send && grouped) {
    const label = [...send.childNodes].find((n) => n.nodeType === Node.TEXT_NODE && n.textContent?.trim());
    const interject = replied.length > 0 && variant !== "dock";
    if (interject) {
      send.classList.remove("note-received");
      send.classList.add("btn-primary");
      send.querySelector(".note-check")?.remove();
    }
    const current = label?.textContent?.trim() ?? "";
    const want = interject ? " 插话 " : current === "已收到" || current === "全部已收到" ? " 全部已收到 " : null;
    if (label && want && label.textContent !== want) label.textContent = want;
    const key = send.querySelector<HTMLElement>("kbd");
    if (key) key.style.display = typing ? "none" : "";
  }
  // The fake highlight on the second note. The markdown view may draw its text again, so it is put back whenever it is gone.
  if (annotated && stackEl.value) {
    const body = stackEl.value.querySelectorAll<HTMLElement>(".note-message")[1];
    if (body && !body.querySelector("mark.ng-ann") && body.textContent?.includes(ANNOTATION.phrase)) {
      const walker = document.createTreeWalker(body, NodeFilter.SHOW_TEXT);
      for (let node = walker.nextNode(); node; node = walker.nextNode()) {
        const at = node.textContent?.indexOf(ANNOTATION.phrase) ?? -1;
        if (at < 0) continue;
        const range = document.createRange();
        range.setStart(node, at);
        range.setEnd(node, at + ANNOTATION.phrase.length);
        const mark = document.createElement("mark");
        mark.className = "ng-ann";
        mark.dataset.n = "1";
        range.surroundContents(mark);
        break;
      }
    }
  }
}
onMounted(() => {
  observer = new MutationObserver(probe);
  observer.observe(document.body, { childList: true, subtree: true });
  probe();
});
onBeforeUnmount(() => observer?.disconnect());
</script>

<template>
  <div class="rp-stage ng-stage" :data-scene="scene" :data-variant="variant" :data-target="grouped ? target : undefined" :data-typed="typed ? 'yes' : 'no'" :data-real-open="realOpen ? 'yes' : 'no'">
    <div class="rp-window ng-window" data-platform="mac" :style="windowStyle">
      <div class="rp-body">
        <div
          class="ng-sidebar inbox-root"
          :data-view="mini ? 'collapsed' : 'expanded'"
          data-sidebar="on"
          data-primary="yes"
          data-lights="keep"
          :data-settled="mini ? 'yes' : 'no'"
        >
          <InboxSidebar
            :groups="groups"
            :total="asks.length"
            :note-count="noteCount"
            :selected-id="mini ? null : selected"
            :visited="visited"
            :arriving="none"
            :flashed="none"
            :drafts="none"
            :secondary="none"
            :blocked="false"
            :motion="null"
            :collapsing-group="null"
          />
        </div>
        <div v-if="!mini" class="ng-divider"></div>
        <div v-if="!mini" class="rp-main ng-main"><PopupView /></div>
      </div>
      <div class="rp-lights" aria-hidden="true"><i></i><i></i><i></i></div>
      <div v-if="mini" class="ng-mini-ring" aria-hidden="true"></div>
    </div>

    <!-- The older notes of the session: cards above the real one, in the order they came. -->
    <Teleport v-if="!mini && grouped && stackEl" :to="stackEl">
      <article v-for="(note, i) in siblings" :key="note.id" class="ng-note" :data-picked="variant === 'dock' && target === i + 1 ? 'yes' : 'no'">
        <header class="ng-head">
          <span class="note-tag"><svg viewBox="0 0 24 24" aria-hidden="true"><rect x="3" y="5" width="18" height="14" rx="3" /><path d="m4 8 8 5.5L20 8" /></svg>留言</span>
          <span class="ng-time">{{ note.time }}</span>
          <span v-if="variant === 'dock' && target === i + 1" class="ng-replying">回复中</span>
          <span class="ng-actions">
            <button v-if="variant === 'dock'" class="ng-ico" type="button" title="回复这一条" aria-label="回复这一条"><svg viewBox="0 0 24 24" aria-hidden="true"><path d="M9 14 4 9l5-5" /><path d="M4 9h10.5a5.5 5.5 0 0 1 0 11H11" /></svg></button>
            <!-- A note with a reply is not "only received": the reply has to go first. -->
            <button v-if="!slots[i].text" class="ng-ico" type="button" title="只把这一条标为已收到" aria-label="只把这一条标为已收到"><svg viewBox="0 0 24 24" aria-hidden="true"><path d="m5 12.5 4.5 4.5L19 7" /></svg></button>
          </span>
        </header>
        <MarkdownContent class="note-message" :source="note.text" />
        <template v-if="variant === 'ghost'">
          <div v-if="slots[i].mode === 'editing'" class="ng-slot ng-edit answer-composer is-collapsible">
            <div class="input-wrap" :class="{ 'has-text': !!slots[i].text }">
              <textarea class="textarea collapsed" rows="1" placeholder="回复这条留言" :value="slots[i].text" readonly></textarea>
              <div v-if="slots[i].text" class="composer-actions">
                <button class="ng-finish" type="button">完成 <kbd class="sc">⌘↵</kbd></button>
                <button class="img-btn" type="button" aria-label="添加图片"><svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><rect x="3" y="3" width="18" height="18" rx="2" /><circle cx="8.5" cy="8.5" r="1.6" /><path d="M21 15l-5-5L5 21" /></svg></button>
              </div>
            </div>
          </div>
          <div v-else-if="slots[i].mode === 'done'" class="ng-slot ng-done">
            <div class="ng-bubble">
              <svg class="ng-bubble-ico" viewBox="0 0 24 24" aria-hidden="true"><path d="M9 14 4 9l5-5" /><path d="M4 9h10.5a5.5 5.5 0 0 1 0 11H11" /></svg>
              <div class="ng-bubble-text">{{ slots[i].text }}</div>
              <span class="ng-bubble-actions">
                <button class="ng-ico" type="button" title="修改" aria-label="修改"><svg viewBox="0 0 24 24" aria-hidden="true"><path d="M4 20h4L19 9a2.8 2.8 0 0 0-4-4L4 16z" /><path d="m13.5 6.5 4 4" /></svg></button>
                <button class="ng-ico" type="button" title="删除这条回复" aria-label="删除这条回复"><svg viewBox="0 0 24 24" aria-hidden="true"><path d="M6 6l12 12M18 6 6 18" /></svg></button>
              </span>
            </div>
          </div>
          <button v-else class="ng-ghost" type="button"><svg viewBox="0 0 24 24" aria-hidden="true"><path d="M9 14 4 9l5-5" /><path d="M4 9h10.5a5.5 5.5 0 0 1 0 11H11" /></svg>回复这条</button>
        </template>
        <div v-else-if="variant === 'inline'" class="answer-composer is-collapsible ng-reply">
          <div class="input-wrap" :class="{ 'has-text': typed && i + 1 === target }">
            <textarea class="textarea collapsed" rows="1" placeholder="回复这条留言" :value="typed && i + 1 === target ? REPLY_TEXT : ''" readonly></textarea>
            <div v-if="typed && i + 1 === target" class="composer-actions">
              <button class="img-btn" type="button" aria-label="添加图片"><svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><rect x="3" y="3" width="18" height="18" rx="2" /><circle cx="8.5" cy="8.5" r="1.6" /><path d="M21 15l-5-5L5 21" /></svg></button>
            </div>
          </div>
        </div>
      </article>
    </Teleport>

    <!-- The head of the real (newest) note. -->
    <Teleport v-if="!mini && grouped && contentEl" :to="contentEl">
      <header class="ng-head ng-head-real">
        <span class="note-tag"><svg viewBox="0 0 24 24" aria-hidden="true"><rect x="3" y="5" width="18" height="14" rx="3" /><path d="m4 8 8 5.5L20 8" /></svg>留言</span>
        <span class="ng-time">{{ NOTES[total - 1].time }}</span>
        <span v-if="variant === 'dock' && target === total" class="ng-replying">回复中</span>
        <span class="ng-actions">
          <button v-if="variant === 'dock'" class="ng-ico" type="button" title="回复这一条" aria-label="回复这一条"><svg viewBox="0 0 24 24" aria-hidden="true"><path d="M9 14 4 9l5-5" /><path d="M4 9h10.5a5.5 5.5 0 0 1 0 11H11" /></svg></button>
          <button v-if="!slots[total - 1].text" class="ng-ico" type="button" title="只把这一条标为已收到" aria-label="只把这一条标为已收到"><svg viewBox="0 0 24 24" aria-hidden="true"><path d="m5 12.5 4.5 4.5L19 7" /></svg></button>
        </span>
      </header>
      <!-- Ghost variant: while the newest note's field is folded, its reply is the quiet row too. -->
      <button v-if="variant === 'ghost' && !realOpen" class="ng-ghost ng-ghost-real" type="button"><svg viewBox="0 0 24 24" aria-hidden="true"><path d="M9 14 4 9l5-5" /><path d="M4 9h10.5a5.5 5.5 0 0 1 0 11H11" /></svg>回复这条</button>
    </Teleport>

    <!-- Dock variant: the field at the bottom says which note it answers, and one click picks another. -->
    <Teleport v-if="!mini && grouped && paneEl" :to="paneEl">
      <div class="ng-chip-row">
        <button class="ng-chip" type="button" :class="{ open: picking, off: target !== total }">
          <svg class="ng-chip-ico" viewBox="0 0 24 24" aria-hidden="true"><path d="M9 14 4 9l5-5" /><path d="M4 9h10.5a5.5 5.5 0 0 1 0 11H11" /></svg>
          回复第 {{ target }} 条<span v-if="target === total" class="ng-chip-dim">（最新）</span>
          <span class="ng-chip-quote">{{ quote(NOTES[target - 1].text) }}…</span>
          <svg class="ng-chip-caret" viewBox="0 0 24 24" aria-hidden="true"><path d="m6 9 6 6 6-6" /></svg>
        </button>
        <div v-if="picking" class="ng-menu" role="listbox">
          <div class="ng-menu-head">回复哪一条</div>
          <button v-for="(note, i) in NOTES" :key="note.id" class="ng-menu-item" :class="{ on: i + 1 === target }" type="button" role="option">
            <span class="ng-menu-idx">{{ i + 1 }}</span>
            <span class="ng-menu-text">{{ quote(note.text, 40) }}</span>
            <span class="ng-menu-time">{{ note.time }}</span>
            <svg v-if="i + 1 === target" class="ng-menu-check" viewBox="0 0 24 24" aria-hidden="true"><path d="m5 12.5 4.5 4.5L19 7" /></svg>
          </button>
        </div>
      </div>
    </Teleport>

  </div>
</template>
