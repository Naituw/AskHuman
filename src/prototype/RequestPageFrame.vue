<script setup lang="ts">
// One popup window for the "one page for a session's requests" prototype. The real PopupView runs inside a fake window and
// shows the session's newest request, a question, as the product does; the real InboxSidebar lists the requests, with the
// session's two notes and its question folded into one row. What the design adds is drawn around them: the notes as cards
// above the question, each with its head and its reply, and the question's own head. The scene comes from the URL (see
// requestPageMock.ts).
import { computed, onBeforeUnmount, onMounted, shallowRef } from "vue";
import PopupView from "../views/PopupView.vue";
import InboxSidebar from "../views/popup/InboxSidebar.vue";
import MarkdownContent from "../components/MarkdownContent.vue";
import type { PopupInboxRequest } from "../lib/types";
import { inboxKind } from "../views/popup/inboxQueue";
import { NOTES, PAGE_GROUP, QUESTION, REPLY_TEXT, readParams, sidebarRequests } from "./requestPageMock";
import "./replyMenu.css";
import "./noteGroup.css";
import "./requestPage.css";

const params = readParams();
const scene = params.scene;
const folded = scene !== "before";
const mini = scene === "mini";
const SIDEBAR = 252;

// A note's reply slot is quiet ("↩ 回复这条") until it is used; being typed in it is a field (⌘↵ in it finishes the reply);
// finished it is a bubble that waits for the page to be sent.
type Mode = "ghost" | "editing" | "done";
interface Slot { mode: Mode; text: string }
const slots: Slot[] = NOTES.map(() => ({ mode: "ghost", text: "" }));
if (scene === "editing") slots[1] = { mode: "editing", text: REPLY_TEXT };
if (scene === "ready") slots[1] = { mode: "done", text: REPLY_TEXT };
// While a reply with words is being typed ⌘↵ belongs to that field ("完成 ⌘↵"), so the footer's button gives up its keycap.
const typing = scene === "editing";
// An answer is chosen in the `ready` scene: Send is the one thing left to press.
const answered = scene === "ready";

const windowStyle = {
  "--rp-win-w": `${mini ? SIDEBAR : params.width + SIDEBAR + 6}px`,
  "--rp-win-h": mini ? "auto" : `${params.height}px`,
};

const requests = sidebarRequests();
const isNote = (r: PopupInboxRequest) => inboxKind(r) === "note";
const asks = requests.filter((r) => !isNote(r));
const noteCount = requests.filter(isNote).length;
const groups = computed(() => {
  const byProject = new Map<string, PopupInboxRequest[]>();
  for (const request of requests) {
    const list = byProject.get(request.project) ?? [];
    list.push(request);
    byProject.set(request.project, list);
  }
  return [...byProject].map(([path, list]) => ({ path, requests: list }));
});
// The session's row is the one that is open; the notes' and the question's are read, so that only the other notes show a dot.
const visited = new Set(requests.filter((r) => r.requestId !== "rp-n9").map((r) => r.requestId));
const none = new Set<string>();
const selected = QUESTION.id;

const contentEl = shallowRef<HTMLElement | null>(null);
const stackEl = shallowRef<HTMLElement | null>(null);
let observer: MutationObserver | undefined;
let chosen = false;

function probe() {
  const root = document.querySelector<HTMLElement>(".ng-main .popup-main");
  const content = root?.querySelector<HTMLElement>(".content") ?? null;
  contentEl.value = content;
  if (content && folded && !stackEl.value) {
    const slot = document.createElement("div");
    slot.className = "ng-stack";
    content.prepend(slot);
    stackEl.value = slot;
  }
  // The folded row says what it holds beside the question: the notes that came before it.
  if (folded) {
    const entry = document.querySelector<HTMLElement>(`.ng-sidebar [data-inbox-row="${PAGE_GROUP.anchor}"]`)?.closest<HTMLElement>(".inbox-entry");
    const tag = entry?.querySelector<HTMLElement>(".inbox-kind");
    if (tag && tag.textContent !== `+${NOTES.length} 留言`) tag.textContent = `+${NOTES.length} 留言`;
    // A question cannot be marked received: the row has no "all received" mark.
    entry?.querySelector(".flag-ack")?.remove();
  }
  // The footer: "answer later" sits beside Cancel, as it does in the inbox window (the prototype's popup has no inbox).
  const footer = root?.querySelector<HTMLElement>(".footer");
  if (footer && folded && !footer.querySelector(".btn-later")) {
    const later = document.createElement("button");
    later.type = "button";
    later.className = "btn btn-later";
    later.textContent = "稍后回答";
    footer.querySelector(".btn")?.after(later);
  }
  const send = footer?.querySelector<HTMLElement>(".btn-primary");
  const key = send?.querySelector<HTMLElement>("kbd");
  if (key && folded) key.style.display = typing ? "none" : "";
  // Choose the first answer through the real control, as a person would.
  if (answered && !chosen) {
    const option = root?.querySelector<HTMLElement>(".options > *");
    if (option) {
      chosen = true;
      option.click();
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
  <div class="rp-stage ng-stage rq-stage" :data-scene="scene" :data-folded="folded ? 'yes' : 'no'">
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
            :note-groups="folded ? [PAGE_GROUP] : []"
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

    <!-- The notes the Agent left before it asked: cards above the question, in the order they came. -->
    <Teleport v-if="!mini && folded && stackEl" :to="stackEl">
      <article v-for="(note, i) in NOTES" :key="note.id" class="ng-note">
        <header class="ng-head">
          <span class="note-tag"><svg viewBox="0 0 24 24" aria-hidden="true"><rect x="3" y="5" width="18" height="14" rx="3" /><path d="m4 8 8 5.5L20 8" /></svg>留言</span>
          <span class="ng-time">{{ note.time }}</span>
          <span class="ng-actions">
            <!-- A note with a reply is not "only received": the reply has to go first. -->
            <button v-if="!slots[i].text" class="ng-ico" type="button" title="只把这一条标为已收到" aria-label="只把这一条标为已收到"><svg viewBox="0 0 24 24" aria-hidden="true"><path d="m5 12.5 4.5 4.5L19 7" /></svg></button>
          </span>
        </header>
        <MarkdownContent class="note-message" :source="note.text" />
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
      </article>
    </Teleport>

    <!-- The head of the real request, the question: the same row as a note's, without the check (a question cannot be "only received"). -->
    <Teleport v-if="!mini && folded && contentEl" :to="contentEl">
      <header class="ng-head ng-head-real">
        <span class="rq-tag"><svg viewBox="0 0 24 24" aria-hidden="true"><circle cx="12" cy="12" r="9" /><path d="M9.6 9.4a2.5 2.5 0 1 1 3.6 2.2c-.8.4-1.2 1-1.2 1.8" /><path d="M12 17h.01" /></svg>提问</span>
        <span class="ng-time">{{ QUESTION.time }}</span>
      </header>
    </Teleport>
  </div>
</template>
