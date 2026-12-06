// The inbox groups notes and routes page actions to their individual cores.
import { computed, nextTick, ref, shallowReactive, watch, type Ref } from "vue";
import { primaryModifierPressed } from "../../lib/platform";
import {
  noteMemberOf,
  REPLY_PRIMARY,
  type NoteAction,
  type PageMemberLink,
  type PageAnnotationList,
  type PageMemberPort,
} from "./pageMemberLink";
import type { PageProjection } from "./requestPageProjection";
import { useMixedPageSend, type MixedSendPlan } from "./useMixedPageSend";
import type { DiscardSummary } from "./mixedPageCancel";

export function useRequestPage(deps: {
  projection: Readonly<Ref<PageProjection>>;
  /** The request whose page is shown. */
  active: Readonly<Ref<string | null>>;
  /** The window is open (not the small list). */
  expanded: Readonly<Ref<boolean>>;
  /** A note's core can show its card (reactive). A note that arrives while the page is open joins it once it can. */
  ready: (id: string) => boolean;
  /** The note ended: it was handled elsewhere (or it went with this page). */
  ended?: (id: string) => boolean;
  /** The page's notes are about to go one after another: the cards stay until the last has gone (H7). */
  beginSend: (ids: readonly string[]) => void;
  /** The send is over: every note went, or it stopped at one that could not. */
  endSend: (outcome: "all" | "stopped") => void;
  beginMixedSend: (plan: MixedSendPlan) => void;
  pending: (id: string) => boolean;
  mixedSendFailed: (id: string, reason: "member" | "answer") => void;
  /** The check on a card that holds nothing: take just this note as received. */
  acknowledge?: (id: string) => void;
}) {
  const rowFor = (id: string) => deps.projection.value.byMember.get(id);
  const rowOf = (id: string) => rowFor(id)?.representativeId ?? id;
  /** The currently displayed row (singleton or multi-card), if the window is expanded. */
  const activeRow = computed(() => (deps.expanded.value && deps.active.value !== null ? rowFor(deps.active.value) ?? null : null));
  /** The multi-card row whose page is open, if any. */
  const page = computed(() => (activeRow.value && activeRow.value.memberIds.length > 1 ? activeRow.value : null));
  /** The page's notes that can be shown. A new note joins when its core is ready. */
  const members = computed<readonly string[]>(() => (page.value?.noteIds ?? []).filter(deps.ready));

  // Reactive, because the page's footer and lists follow whichever cards have registered.
  const ports = shallowReactive(new Map<string, PageMemberPort>());
  const links = new Map<string, PageMemberLink>();
  const notePort = (id: string) => { const port = ports.get(id); return port?.kind === "note" ? port : undefined; };
  const askPort = (id: string | null | undefined) => { const port = id ? ports.get(id) : undefined; return port?.kind === "ask" ? port : undefined; };
  const portsOf = () => members.value.flatMap(id => { const port = notePort(id); return port ? [{ id, port }] : []; });
  const annotationPorts = () => (page.value?.memberIds ?? []).flatMap(id => {
    const port = ports.get(id);
    return port ? [{ id, port }] : [];
  });
  /** The member whose card holds `node`, if the page has one. */
  function cardOf(node: EventTarget | null): string | null {
    const id = noteMemberOf(node);
    if (id !== null && page.value?.noteIds.includes(id)) return id;
    return portsOf().find(({ port }) => port.ownsDockElement(node))?.id ?? null;
  }

  function editingMember(element: Element | null): string | null {
    const id = noteMemberOf(element);
    if (id !== null) return id;
    for (const [id, port] of ports) {
      if (port.kind === "note" && port.ownsDockElement(element)) return id;
    }
    return null;
  }

  /** The open page's note card under the pointer, including a note waiting for the question to load. */
  function noteCardAt(element: Element): string | null {
    return cardOf(element) ?? element.closest("[data-note-drop-member]")?.getAttribute("data-note-drop-member") ?? null;
  }

  /** Sidebar and body drops use the question, or the existing H11 rule for a notes-only page. */
  function dropMember(id: string): string {
    const row = rowFor(id);
    if (!row || row.memberIds.length === 1) return id;
    if (row.askId !== null) return row.askId;
    if (page.value === row) {
      const writing = cardOf(document.activeElement);
      if (writing) return writing;
    }
    return row.faceId;
  }

  // ---- The reply slots (H5): one card's field is open at a time ----
  const rawOpen = ref<string | null>(null);
  /** The user chose a field (pressed a row, or was writing in one when the page formed): the default no longer moves. */
  let chosen = false;
  const openId = computed(() => (rawOpen.value && members.value.includes(rawOpen.value) ? rawOpen.value : null));
  function focusedOpenReply() {
    const id = openId.value;
    if (id === null) return;
    const port = notePort(id)!;
    if (port.replyActivity(document.activeElement) !== null) return { id, port };
  }

  /** The control a card's reply slot offers to the keyboard in the state it is in: its quiet row, or its bubble's edit button. */
  function refocus(id: string) {
    void nextTick(() => {
      if (!members.value.includes(id) || openId.value === id) return;
      document.querySelector<HTMLElement>(`[data-note-reply="${CSS.escape(id)}"] ${REPLY_PRIMARY}`)!
        .focus({ preventScroll: true });
    });
  }

  function chooseReply(id: string) {
    const port = notePort(id);
    if (!port || !members.value.includes(id)) return;
    // Dictation belongs to the field it was started in: moving to another card ends it.
    for (const other of portsOf()) if (other.id !== id && other.port.state.listening.value) other.port.stopSpeech();
    rawOpen.value = id;
    chosen = true;
    handFocusToQuestionId = null;
    return port;
  }

  function open(id: string) {
    const port = chooseReply(id);
    if (!port) return;
    // The field is drawn once the state has changed; the caret goes in then.
    void nextTick(() => { if (rawOpen.value === id) port.focusReply(); });
  }
  function leave(id: string) {
    if (rawOpen.value === id) rawOpen.value = null;
  }
  function finish(id: string) {
    if (rawOpen.value !== id) return;
    rawOpen.value = null;
    refocus(id);
  }
  function clear(id: string) {
    const port = notePort(id);
    if (!port) return;
    // The keyboard's focus was on the cross, which goes with the bubble: it moves on to the card's quiet row.
    const inside = cardOf(document.activeElement) === id;
    port.clearReply();
    if (rawOpen.value === id) rawOpen.value = null;
    if (inside) refocus(id);
  }
  function escapeKey(event: KeyboardEvent): boolean {
    const id = openId.value;
    if (!id || (mixedPage.value && !focusedOpenReply())) return false;
    event.preventDefault();
    rawOpen.value = null;
    refocus(id);
    return true;
  }

  // ---- The footer (H8) ----
  const action = computed<NoteAction>(() => {
    let result: NoteAction = "received";
    for (const { port } of portsOf()) {
      const own = port.state.action.value;
      if (own === "wake") return "wake";
      if (own === "interject" || result === "received") result = own;
    }
    return result;
  });
  const sending = computed(() => portsOf().some(({ port }) => port.state.submitting.value));
  const busy = computed(() => sending.value || portsOf().some(({ port }) => port.state.picturesPending.value));
  /** The notes that have gone: their cards stay, drawn as done, until the page has gone (or the notes that did not go are all that is left). */
  const sent = computed<ReadonlySet<string>>(() => new Set(portsOf().filter(({ port }) => port.state.submitting.value).map(({ id }) => id)));
  const keyOnFinish = computed(() => {
    const id = openId.value;
    return !!id && notePort(id)?.state.typed.value === true;
  });
  const mixedPage = computed(() => !!page.value?.askId);
  const mixedFinishId = computed(() => {
    const id = openId.value;
    if (!mixedPage.value || !id) return null;
    const port = notePort(id)!;
    return port.state.replyFilled.value && port.state.focusedReplyActivity.value !== null ? id : null;
  });
  // ---- Sending the page (H6–H9) ----
  // Request IDs identify the visit and its membership, including notes whose cores are still loading.
  const wakePageKey = computed(() => page.value && !mixedPage.value
    ? JSON.stringify([page.value.noteIds, members.value]) : null);
  const wakeTarget = ref<{ ids: readonly string[]; seenIds: readonly string[] } | null>(null);
  const wakeOpen = computed(() => wakeTarget.value !== null);
  watch(wakePageKey, () => {
    const target = wakeTarget.value;
    if (!target) return;
    const current = page.value && !mixedPage.value ? page.value.noteIds : [];
    const stillValid = target.ids.every(id => current.includes(id))
      && current.every(id => target.seenIds.includes(id));
    if (!stillValid) dismissWake();
  });
  const running = ref(false);
  function cancellationMembers(id: string) {
    const row = page.value;
    if (running.value || row?.askId !== id || !deps.pending(id)) return;
    const ids = row.memberIds.filter(deps.pending);
    if (ids.length < 2) return;
    const summaries = new Map<string, Readonly<DiscardSummary>>();
    for (const member of ids) {
      const port = ports.get(member);
      // A draft claim can complete only after this request was registered and reported ready.
      if (!port?.state.discardReady.value
        || port.state.picturesPending.value || port.state.submitting.value) return;
      summaries.set(member, port.state.discardSummary.value);
    }
    return { row, summaries };
  }
  const mixedSend = useMixedPageSend({
    running,
    row: () => page.value,
    pending: deps.pending,
    ready: deps.ready,
    port: id => ports.get(id),
    begin: deps.beginMixedSend,
    end: deps.endSend,
    failed: deps.mixedSendFailed,
  });
  /**
   * Every note goes on its own route (acknowledge, interject, wake), oldest first, so that the Agent reads the replies in
   * the order the notes were left. It stops at the first note that cannot go: that one and the ones after it stay on the
   * page with what they hold, those before it are not taken back, and sending again carries on from there (H7). A note that
   * was handled elsewhere meanwhile is not a failure: it leaves by itself and the rest go on.
   */
  async function sendAll(wake = false, frozenIds?: readonly string[]) {
    const pageKey = wakePageKey.value;
    if (running.value || wakeOpen.value || (!frozenIds && busy.value) || pageKey === null) return;
    const seenIds = [...page.value!.noteIds];
    const ids = members.value.filter(id => !deps.ended?.(id) && (!frozenIds || frozenIds.includes(id)));
    if (!ids.length) return;
    if (!wake && action.value === "wake") {
      wakeTarget.value = { ids, seenIds };
      return;
    }
    running.value = true;
    // A resumed batch still holds previously sent cards until their terminal events arrive.
    deps.beginSend(frozenIds ? members.value.filter(id => ids.includes(id) || sent.value.has(id)) : ids);
    let outcome: "all" | "stopped" = "all";
    try {
      for (const [index, id] of ids.entries()) {
        const port = notePort(id);
        if (!deps.pending(id)) continue;
        if (!port || (frozenIds && (mixedPage.value || !members.value.includes(id)))) {
          outcome = "stopped";
          break;
        }
        const result = await port.submit(wake && port.state.action.value === "wake");
        if (result === "sent" || result === "ended") continue;
        outcome = "stopped";
        // The session's state changed under the page: the one question is asked again, for the notes still to go.
        if (result === "needsWake") {
          const remaining = ids.slice(index);
          const current = page.value && !mixedPage.value ? page.value.noteIds : [];
          if (remaining.every(item => current.includes(item)) && current.every(item => seenIds.includes(item))) {
            wakeTarget.value = { ids: remaining, seenIds };
          }
        }
        break;
      }
    } finally {
      deps.endSend(outcome);
    }
  }
  function sendPage() {
    void sendAll();
  }
  function finishReplyForSend(): boolean {
    const id = mixedPage.value ? mixedFinishId.value : keyOnFinish.value ? openId.value : null;
    if (!id) return false;
    finish(id);
    return true;
  }
  function sendKey() {
    if (!finishReplyForSend()) sendPage();
  }
  function dismissWake() {
    wakeTarget.value = null;
  }
  function confirmWake() {
    const target = wakeTarget.value;
    dismissWake();
    const current = page.value && !mixedPage.value ? page.value.noteIds : [];
    if (target && target.ids.every(id => current.includes(id) && deps.pending(id))
      && current.every(id => target.seenIds.includes(id))) {
      void sendAll(true, target.ids);
    }
  }

  // ---- The page's list of notes on passages (H10) ----
  const listOpen = ref(false);
  const listIndex = ref(0);
  let listReturnFocus: HTMLElement | null = null;
  const annotationGroups = computed(() => annotationPorts().flatMap(({ id, port }) => {
    const notes = port.state.notes.value;
    return notes.length ? [{ id, heading: port.state.heading.value, notes }] : [];
  }));
  const noteCount = computed(() => annotationGroups.value.reduce((sum, group) => sum + group.notes.length, 0));
  const noteRows = computed(() => annotationGroups.value.flatMap(group => group.notes.map(note => ({ id: group.id, note: note.id }))));
  watch(noteCount, count => { if (count === 0) closeList(false); });

  function closeList(restore = true) {
    if (!listOpen.value) return;
    listOpen.value = false;
    const target = listReturnFocus;
    listReturnFocus = null;
    // Synchronously: an editor that opens next remembers where the focus is, and the list's rows are still there to lose it.
    if (restore && target?.isConnected) target.focus({ preventScroll: true });
  }
  function openList() {
    if (listOpen.value || noteCount.value === 0 || annotationPorts().some(({ port }) => port.state.modal.value)) return;
    const active = document.activeElement;
    listReturnFocus = active instanceof HTMLElement && active !== document.body ? active : null;
    listIndex.value = 0;
    listOpen.value = true;
  }
  const noteList: PageAnnotationList = {
    groups: annotationGroups,
    count: noteCount,
    open: listOpen,
    index: listIndex,
    toggle: () => { if (listOpen.value) closeList(); else openList(); },
    close: closeList,
    locate: (id, note) => ports.get(id)?.locateNote(note),
    edit: (id, note) => {
      closeList();
      ports.get(id)?.editNote(note);
    },
    remove: (id, note) => {
      ports.get(id)?.removeNote(note);
      if (noteCount.value === 0) closeList();
      else listIndex.value = Math.min(listIndex.value, noteRows.value.length - 1);
    },
  };
  /** The list's keys, the rules of a single note's list (useAnnotations) over every card's notes. */
  function listKey(event: KeyboardEvent): boolean {
    if (event.isComposing || event.keyCode === 229) return true;
    const mod = primaryModifierPressed(event);
    const key = event.key.length === 1 ? event.key.toLowerCase() : event.key;
    if (mod && key === "w") return false;
    if (key === "Escape") {
      event.preventDefault();
      closeList();
      return true;
    }
    if (mod || event.altKey) return true;
    const count = noteRows.value.length;
    const row = noteRows.value[listIndex.value];
    if (key === "ArrowDown" || key === "ArrowUp") {
      event.preventDefault();
      if (count > 0) listIndex.value = (listIndex.value + (key === "ArrowDown" ? 1 : count - 1)) % count;
    } else if (key === "Enter") {
      // Enter on a row's own button keeps its native click.
      if (event.target instanceof Element && event.target.closest("button")) return true;
      event.preventDefault();
      if (row) noteList.locate(row.id, row.note);
    } else if (key === "e" && !event.shiftKey) {
      event.preventDefault();
      if (row) noteList.edit(row.id, row.note);
    } else if (key === "Delete" || key === "Backspace") {
      event.preventDefault();
      if (row) noteList.remove(row.id, row.note);
    }
    return true;
  }

  // The field that is open by default: a page that comes up starts with its newest card's field open when that card holds
  // nothing, the way a single note's field is ready to type in, and the default follows the newest while the notes arrive,
  // until the user chooses a field. Whatever else a card holds stays as it was left.
  const newestOf = () => members.value[members.value.length - 1] as string | undefined;
  const filled = (id: string | undefined) => !!id && notePort(id)?.state.replyFilled.value === true;
  const isOpenReplyActive = (id: string) => {
    const port = notePort(id);
    const active = document.activeElement;
    return !!port && (
      port.replyActivity(active) === "editing"
      || port.ownsReplyControl(active)
      || port.state.replyFilled.value
      || port.state.picturesPending.value
      || port.state.listening.value
    );
  };
  let handFocusToQuestionId: string | null = null;
  let pendingLoneNoteId: string | null = null;
  const loneNoteId = computed(() =>
    activeRow.value && activeRow.value.memberIds.length === 1 && activeRow.value.askId === null
      ? activeRow.value.noteIds[0] ?? null
      : null
  );
  watch(
    () => [page.value?.rowKey ?? null, loneNoteId.value] as const,
    ([key], prev) => {
      const prevKey = prev?.[0] ?? null;
      const formerLoneNoteId = prev?.[1] ?? null;
      if (prev !== undefined && key === prevKey) return;

      closeList(false);
      // A mixed page opens quietly. Only an actively used or explicitly opened note reply stays open;
      // when an untouched default note field actually collapses as a question joins, hand focus to the
      // arriving question if it is already in view.
      const askId = page.value?.askId ?? null;
      const mixed = askId !== null;
      const active = document.activeElement;
      const passiveFocus = !active || active === document.body
        || portsOf().some(({ port }) => port.replyActivity(active) === "idle");
      if (rawOpen.value !== null && page.value?.noteIds.includes(rawOpen.value)) {
        pendingLoneNoteId = null;
        if (!mixed || chosen || isOpenReplyActive(rawOpen.value)) {
          if (mixed) chosen = true;
          handFocusToQuestionId = null;
          return;
        }
        rawOpen.value = null;
        chosen = false;
        handFocusToQuestionId = passiveFocus ? askId : null;
        return;
      }
      chosen = false;
      const fromLoneNote = mixed && formerLoneNoteId !== null && page.value?.noteIds.includes(formerLoneNoteId) === true;
      pendingLoneNoteId = fromLoneNote ? formerLoneNoteId : null;
      const editing = key && portsOf().find(({ id, port }) =>
        port.replyActivity(active) === "editing"
        || (mixed && port.ownsReplyControl(active))
        || port.state.listening.value
        || port.state.picturesPending.value
        || (fromLoneNote && id === formerLoneNoteId && port.state.replyFilled.value)
      );
      if (editing) {
        rawOpen.value = editing.id;
        chosen = true;
        handFocusToQuestionId = null;
      } else {
        rawOpen.value = key && !mixed && !filled(newestOf()) ? newestOf() ?? null : null;
        handFocusToQuestionId = fromLoneNote && passiveFocus ? askId : null;
      }
    },
    { immediate: true },
  );
  const readyAskId = computed(() => {
    const id = page.value?.askId ?? null;
    return id !== null && deps.ready(id) && askPort(id) ? id : null;
  });
  watch(readyAskId, id => {
    if (!id) return;
    const shouldHandFocus = handFocusToQuestionId === id;
    if (shouldHandFocus) handFocusToQuestionId = null;
    void nextTick(() => {
      if (page.value?.askId === id) pendingLoneNoteId = null;
      if (!shouldHandFocus || page.value?.askId !== id || openId.value !== null) return;
      const active = document.activeElement;
      const passive = !active || active === document.body
        || portsOf().some(({ port }) => port.replyActivity(active) === "idle");
      if (!passive) return;
      askPort(id)?.focusDefaultIfVisible();
    });
  }, { flush: "post" });
  watch(newestOf, (newest, before) => {
    if (!page.value || mixedPage.value || chosen || !newest || !before || rawOpen.value !== before) return;
    const activity = notePort(before)?.replyActivity(document.activeElement);
    if (activity === "editing") {
      chosen = true;
      return;
    }
    if (filled(before)) return;
    rawOpen.value = newest;
    if (activity === "idle") void nextTick(() => { if (rawOpen.value === newest) notePort(newest)!.focusDefaultReply(); });
  });

  function stopSpeech(requestId?: string): boolean {
    let stopped = false;
    for (const { id, port } of annotationPorts()) {
      if ((requestId !== undefined && id !== requestId) || !port.state.listening.value) continue;
      port.stopSpeech();
      stopped = true;
    }
    return stopped;
  }

  const shared = {
    openId, open, leave, finish, clear, escapeKey, action, sending, busy, keyOnFinish, noteList, sendPage, sendKey, finishReplyForSend,
    sent, wakeOpen, dismissWake, confirmWake, mixedPage, mixedFinishId,
    acknowledge: (id: string) => { deps.acknowledge?.(id); },
    routeSpeech: (onQuestion: () => void) => {
      if (mixedPage.value) {
        const reply = focusedOpenReply();
        if (reply) reply.port.toggleSpeech();
        else onQuestion();
        return;
      }
      // The card the focus is in, else the one that is dictating, else the one being typed in, else the newest.
      const target = cardOf(document.activeElement)
        ?? portsOf().find(({ port }) => port.state.listening.value)?.id
        ?? openId.value
        ?? members.value[members.value.length - 1];
      const port = target ? ports.get(target) : undefined;
      if (!target || !port) return;
      if (!port.state.listening.value && openId.value !== target) open(target);
      port.toggleSpeech();
    },
    claimSpeech: (id: string) => {
      for (const other of portsOf()) if (other.id !== id && other.port.state.listening.value) other.port.stopSpeech();
    },
    stopSpeech,
  };

  function linkFor(id: string): PageMemberLink {
    let link = links.get(id);
    if (link) return link;
    link = {
      ...shared,
      // An arriving member belongs to the page before its card is ready to render.
      onPage: computed(() => page.value?.memberIds.includes(id) === true),
      onNotePage: computed(() => page.value?.noteIds.includes(id) === true),
      mixedSend: computed(() => page.value?.askId === id),
      speechPending: () => deps.pending(id),
      canSendPage: intent => mixedSend.canSend(id, intent),
      sendMixed: intent => { void mixedSend.send(id, intent); },
      keepFocusedReply: () => {
        const port = notePort(id);
        if (!port) return;
        const active = document.activeElement;
        if (
          port.replyActivity(active) === "editing"
          || port.ownsReplyControl(active)
          || port.state.listening.value
          || port.state.picturesPending.value
          || (pendingLoneNoteId === id && port.state.replyFilled.value)
        ) {
          chooseReply(id);
        }
      },
      register: port => { if (port) ports.set(id, port); else ports.delete(id); },
      // The page's own list first; else at most one card has a modal open (an annotation editor or list), and each judges for itself whether the key is its own.
      routeKey: event => listOpen.value ? listKey(event) : annotationPorts().some(({ port }) => port.modalKeydown(event)),
      routePaste: event => {
        const target = cardOf(document.activeElement) ?? cardOf(event.target) ?? members.value[members.value.length - 1];
        const port = target ? ports.get(target) : undefined;
        if (!port) return false;
        void port.paste(event);
        return true;
      },
      routeNotePaste: (event, onRefused) => {
        const reply = focusedOpenReply();
        if (!reply) return false;
        const { port } = reply;
        void port.paste(event, () => onRefused(port.state.heading.value.excerpt));
        return true;
      },
      routeAttachmentKey: event => annotationPorts().some(({ port }) => port.attachmentKey(event)),
      routeNativeKey: event => { annotationPorts().some(({ port }) => port.nativeKeydown(event)); },
    };
    links.set(id, link);
    return link;
  }

  /** A request that left: its link goes; its core and its card take themselves off the page as they unmount. */
  function forget(id: string) {
    links.delete(id);
    if (rawOpen.value === id) rawOpen.value = null;
  }

  /**
   * Give the focus back to an element the user had it on, which something took away (a dialog, another page). A reply field of
   * a card that has folded since opens again, instead of the focus going to a field that is not drawn.
   */
  function focusBack(element: HTMLElement) {
    const id = cardOf(element);
    if (element instanceof HTMLTextAreaElement && id && openId.value !== id) {
      chooseReply(id);
      // A remembered editor can be hidden in its waiting pane until the next patch.
      void nextTick(() => element.focus({ preventScroll: true }));
    } else element.focus({ preventScroll: true });
  }

  return { rowFor, rowOf, page, linkFor, forget, noteCardAt, dropMember, editingMember, focusBack, openId, cancellationMembers, stopSpeech,
    reserveCancel: () => { running.value = true; }, releaseSend: () => { running.value = false; } };
}
