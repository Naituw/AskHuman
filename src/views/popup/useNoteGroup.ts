// The note group page's controller (docs/plans/agent-note-groups.md §1.2): which requests form a group, which group's page is
// open, and how the shell reaches the members' cores. It belongs to the inbox, not to any one request: the member that
// is the shell can change (the oldest note leaves) while the page stays.
import { computed, nextTick, ref, shallowReactive, shallowRef, watch, type Ref } from "vue";
import { primaryModifierPressed } from "../../lib/platform";
import type { PopupInboxRequest } from "../../lib/types";
import {
  memberFindPrefix,
  REPLY_PRIMARY,
  type Caret,
  type NoteAction,
  type NoteGroupLink,
  type NoteGroupNoteList,
  type NoteGroupPort,
} from "./noteGroupLink";
import { groupNotes, noteGroupsStage, type NoteGroup } from "./noteGroups";

export function useNoteGroup(deps: {
  requests: Readonly<Ref<readonly PopupInboxRequest[]>>;
  /** The request whose page is shown: a group's page is shown as its anchor's. */
  active: Readonly<Ref<string | null>>;
  /** The window is open (not the small list). */
  expanded: Readonly<Ref<boolean>>;
  /** A note's core can show its card (reactive). A note that arrives while the page is open joins it once it can. */
  ready?: (id: string) => boolean;
  /** The note ended: it was handled elsewhere (or it went with this page). */
  ended?: (id: string) => boolean;
  /** The page's notes are about to go one after another: the cards stay until the last has gone (H7). */
  beginSend?: (ids: readonly string[]) => void;
  /** The send is over: every note went, or it stopped at one that could not. */
  endSend?: (outcome: "all" | "stopped") => void;
  /** The check on a card that holds nothing: take just this note as received. */
  acknowledge?: (id: string) => void;
}) {
  /** The groups among any list of requests (the model asks it of the requests that have not ended). */
  const among = (list: readonly PopupInboxRequest[]): NoteGroup[] => noteGroupsStage.enabled ? groupNotes(list) : [];
  const groups = computed<NoteGroup[]>(() => among(deps.requests.value));
  const byMember = computed(() => {
    const map = new Map<string, NoteGroup>();
    for (const group of groups.value) for (const member of group.members) map.set(member, group);
    return map;
  });
  const groupOf = (id: string | null): NoteGroup | null => (id && byMember.value.get(id)) || null;
  /** The row a request stands in: a group's notes are one row, whose request is the anchor. */
  const rowOf = (id: string) => groupOf(id)?.anchor ?? id;
  /** The group whose page is open, if any. */
  const page = computed(() => deps.expanded.value ? groupOf(deps.active.value) : null);
  /** The page's cards: the group's notes that can be shown (a note that has just arrived joins when its core is ready). */
  const members = computed<readonly string[]>(() => (page.value?.members ?? []).filter(id => deps.ready?.(id) ?? true));

  const slots = shallowReactive(new Map<string, HTMLElement>());
  const scroller = shallowRef<HTMLElement | null>(null);
  const layerHost = shallowRef<HTMLElement | null>(null);
  // Reactive, because the page's panel, footer and lists follow whichever cards have registered.
  const ports = shallowReactive(new Map<string, NoteGroupPort>());
  const links = new Map<string, NoteGroupLink>();
  const portsOf = () => members.value.flatMap(id => { const port = ports.get(id); return port ? [{ id, port }] : []; });
  /** The layout of the panel that is open on the page: the window has one panel, and the shell's grid is drawn for it. */
  const previewLayout = computed(() => {
    for (const { port } of portsOf()) if (port.preview.open.value) return port.preview.layout.value;
    return null;
  });

  /** The member whose card holds `node`, if the page has one. */
  function cardOf(node: EventTarget | null): string | null {
    if (!(node instanceof Node) || !page.value) return null;
    return page.value.members.find(id => slots.get(id)?.contains(node)) ?? null;
  }

  /**
   * Where files dropped on a request go (docs/specs/agent-note-groups.md H11): into the note being written in, if the
   * group's page is open, else into the newest note. A request that is in no group takes them itself.
   */
  function dropDestination(id: string): string {
    const group = groupOf(id);
    if (!group) return id;
    if (page.value === group) {
      const writing = cardOf(document.activeElement);
      if (writing) return writing;
    }
    return group.members[group.members.length - 1];
  }

  // ---- The reply slots (H5): one card's field is open at a time ----
  const rawOpen = ref<string | null>(null);
  /** The user chose a field (pressed a row, or was writing in one when the page formed): the default no longer moves. */
  let chosen = false;
  const openId = computed(() => (rawOpen.value && members.value.includes(rawOpen.value) ? rawOpen.value : null));

  /** The control a card's reply slot offers to the keyboard in the state it is in: its quiet row, or its bubble's edit button. */
  function refocus(id: string) {
    void nextTick(() => slots.get(id)?.querySelector<HTMLElement>(REPLY_PRIMARY)?.focus({ preventScroll: true }));
  }

  function open(id: string) {
    const port = ports.get(id);
    if (!port || !members.value.includes(id)) return;
    // Dictation belongs to the field it was started in: moving to another card ends it.
    for (const other of portsOf()) if (other.id !== id && other.port.state.listening.value) other.port.stopSpeech();
    rawOpen.value = id;
    chosen = true;
    // The field is drawn once the state has changed; the caret goes in then.
    void nextTick(() => { if (rawOpen.value === id) port.focusReply(); });
  }
  /** The page's cards are being moved to the next shell: the focus that leaves them on the way has not been left. */
  let moving = false;
  function leave(id: string) {
    if (moving) return;
    if (rawOpen.value === id) rawOpen.value = null;
  }
  function finish(id: string) {
    if (rawOpen.value !== id) return;
    rawOpen.value = null;
    refocus(id);
  }
  function clear(id: string) {
    const port = ports.get(id);
    if (!port) return;
    // The keyboard's focus was on the cross, which goes with the bubble: it moves on to the card's quiet row.
    const inside = !!slots.get(id)?.contains(document.activeElement);
    port.clearReply();
    if (rawOpen.value === id) rawOpen.value = null;
    if (inside) refocus(id);
  }
  function escapeKey(event: KeyboardEvent): boolean {
    const id = openId.value;
    if (!id) return false;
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
      if (own === "interject") result = "interject";
    }
    return result;
  });
  const sending = computed(() => portsOf().some(({ port }) => port.state.submitting.value));
  const busy = computed(() => sending.value || portsOf().some(({ port }) => port.state.picturesPending.value));
  /** The notes that have gone: their cards stay, drawn as done, until the page has gone (or the notes that did not go are all that is left). */
  const sent = computed<ReadonlySet<string>>(() => new Set(portsOf().filter(({ port }) => port.state.submitting.value).map(({ id }) => id)));
  const keyOnFinish = computed(() => {
    const id = openId.value;
    return !!id && ports.get(id)?.state.typed.value === true;
  });
  // ---- Sending the page (H6–H9) ----
  /** One question for the whole page: it needs waking. */
  const wakeOpen = ref(false);
  let running = false;
  /**
   * Every note goes on its own route (acknowledge, interject, wake), oldest first, so that the Agent reads the replies in
   * the order the notes were left. It stops at the first note that cannot go: that one and the ones after it stay on the
   * page with what they hold, those before it are not taken back, and sending again carries on from there (H7). A note that
   * was handled elsewhere meanwhile is not a failure: it leaves by itself and the rest go on.
   */
  async function sendAll(wake = false) {
    if (running || busy.value) return;
    const ids = members.value.filter(id => !deps.ended?.(id));
    if (!ids.length) return;
    if (!wake && action.value === "wake") { wakeOpen.value = true; return; }
    wakeOpen.value = false;
    running = true;
    deps.beginSend?.(ids);
    let outcome: "all" | "stopped" = "all";
    try {
      for (const id of ids) {
        const port = ports.get(id);
        if (deps.ended?.(id) || !port) continue;
        const result = await port.submit(port.state.action.value === "wake");
        if (result === "sent" || result === "ended" || result === "skipped") continue;
        outcome = "stopped";
        // The session's state changed under the page: the one question is asked again, for the notes still to go.
        if (result === "needsWake") wakeOpen.value = true;
        break;
      }
    } finally {
      running = false;
      deps.endSend?.(outcome);
    }
  }
  function sendPage() {
    void sendAll();
  }
  function sendKey() {
    const id = openId.value;
    // A reply with words in it that is being typed is finished first; the key sends the page only when there is nothing to finish.
    if (id && ports.get(id)?.state.typed.value) finish(id);
    else sendPage();
  }
  function dismissWake() {
    wakeOpen.value = false;
  }
  function confirmWake() {
    if (!wakeOpen.value) return;
    wakeOpen.value = false;
    void sendAll(true);
  }

  // ---- The page's list of notes on passages (H10) ----
  const listOpen = ref(false);
  const listIndex = ref(0);
  let listReturnFocus: HTMLElement | null = null;
  const noteGroups = computed(() => portsOf().flatMap(({ id, port }) => {
    const notes = port.state.notes.value;
    return notes.length ? [{ id, heading: port.state.heading.value, notes }] : [];
  }));
  const noteCount = computed(() => noteGroups.value.reduce((sum, group) => sum + group.notes.length, 0));
  const noteRows = computed(() => noteGroups.value.flatMap(group => group.notes.map(note => ({ id: group.id, note: note.id }))));

  function closeList(restore = true) {
    if (!listOpen.value) return;
    listOpen.value = false;
    const target = listReturnFocus;
    listReturnFocus = null;
    // Synchronously: an editor that opens next remembers where the focus is, and the list's rows are still there to lose it.
    if (restore && target?.isConnected) target.focus({ preventScroll: true });
  }
  function openList() {
    if (listOpen.value || noteCount.value === 0 || portsOf().some(({ port }) => port.state.modal.value)) return;
    const active = document.activeElement;
    listReturnFocus = active instanceof HTMLElement && active !== document.body ? active : null;
    listIndex.value = 0;
    listOpen.value = true;
  }
  const noteList: NoteGroupNoteList = {
    groups: noteGroups,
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
  const filled = (id: string | undefined) => !!id && ports.get(id)?.state.replyFilled.value === true;
  /**
   * The note whose reply field the focus is in, and the caret in it. A note's field is drawn anew when its page forms or
   * dissolves (a single note's field is not a card's), so what the user was doing in it has to be carried over by hand.
   */
  function heldField(): { id: string; words: boolean; caret: Caret } | null {
    const field = document.activeElement;
    if (!(field instanceof HTMLTextAreaElement) || !field.matches("textarea.textarea")) return null;
    const id = field.closest<HTMLElement>("[data-note-reply]")?.dataset.noteReply
      ?? field.closest<HTMLElement>("[data-inbox-request]")?.dataset.inboxRequest;
    return id ? { id, words: field.value.trim() !== "", caret: { start: field.selectionStart, end: field.selectionEnd } } : null;
  }
  watch(() => page.value?.key ?? null, key => {
    closeList(false);
    chosen = false;
    // Runs before the cards are drawn: the field the user is in is still the old one.
    const held = heldField();
    if (key && held?.words && members.value.includes(held.id)) {
      // The page forms around a reply being written: that card's field stays the open one, with the caret where it was.
      rawOpen.value = held.id;
      chosen = true;
      void nextTick(() => { if (rawOpen.value === held.id) ports.get(held.id)?.focusReply(held.caret); });
    } else {
      rawOpen.value = key && !filled(newestOf()) ? newestOf() ?? null : null;
      // The page dissolves into the note that is left: its field is drawn anew, and the focus goes back into it.
      if (!key && held) void nextTick(() => { ports.get(held.id)?.focusReply(held.caret); });
    }
  }, { immediate: true });
  watch(newestOf, (newest, before) => {
    if (!page.value || chosen || !newest || !before || rawOpen.value !== before || filled(before)) return;
    // Nobody has chosen a field and the default one holds nothing: it moves to the newcomer, the focus with it.
    const focused = !!slots.get(before)?.contains(document.activeElement);
    rawOpen.value = newest;
    if (focused) void nextTick(() => { if (rawOpen.value === newest) ports.get(newest)?.focusReply(); });
  });

  // ---- Dictation: one card at a time ----
  function stopSpeech(): boolean {
    let stopped = false;
    for (const { port } of portsOf()) {
      if (!port.state.listening.value) continue;
      port.stopSpeech();
      stopped = true;
    }
    return stopped;
  }

  const shared = {
    openId, open, leave, finish, clear, escapeKey, action, sending, busy, keyOnFinish, noteList, sendPage, sendKey,
    sent, wakeOpen, dismissWake, confirmWake,
    acknowledge: (id: string) => { deps.acknowledge?.(id); },
    routeSpeech: () => {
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

  function linkFor(id: string): NoteGroupLink {
    let link = links.get(id);
    if (link) return link;
    link = {
      ...shared,
      // A note that has just arrived is on the page before its card is: its core builds the card where it will be drawn.
      onPage: computed(() => page.value?.members.includes(id) === true),
      isShell: computed(() => page.value?.anchor === id),
      members,
      slot: computed(() => slots.get(id) ?? null),
      scroller,
      layerHost,
      setSlot: (member, el) => { slots.set(member, el); },
      clearSlot: (member, el) => { if (slots.get(member) === el) slots.delete(member); },
      claimPage: (scrollArea, host) => {
        scroller.value = scrollArea;
        layerHost.value = host;
        // Two shells can overlap while the oldest note leaves and the next takes over: give back only what is still ours.
        return () => {
          if (scroller.value === scrollArea) scroller.value = null;
          if (layerHost.value === host) layerHost.value = null;
        };
      },
      register: port => { if (port) ports.set(id, port); else ports.delete(id); },
      // The page's own list first; else at most one card has a modal open (an annotation editor or list), and each judges for itself whether the key is its own.
      routeKey: event => listOpen.value ? listKey(event) : portsOf().some(({ port }) => port.modalKeydown(event)),
      routePaste: event => {
        const target = cardOf(document.activeElement) ?? cardOf(event.target) ?? members.value[members.value.length - 1];
        const port = target ? ports.get(target) : undefined;
        if (!port) return false;
        void port.paste(event);
        return true;
      },
      findSegments: () => portsOf().flatMap(({ id: member, port }) => port.findSegments(memberFindPrefix(member))),
      routeFindKey: event => {
        // Only the keys of an attachment panel that a card other than the shell opened are that card's; the shell's find does the rest.
        if (!(event.target instanceof Element) || !event.target.closest(".attachment-preview")) return false;
        const owner = portsOf().find(({ port }) => port.preview.open.value);
        if (!owner || owner.id === page.value?.anchor) return false;
        return owner.port.findKey(event);
      },
      previewLayout,
      openingPreview: opener => {
        for (const other of portsOf()) if (other.id !== opener) other.port.preview.close();
      },
      routeAttachmentKey: event => portsOf().some(({ port }) => port.attachmentKey(event)),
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
    const id = element.closest<HTMLElement>("[data-note-reply]")?.dataset.noteReply;
    if (element instanceof HTMLTextAreaElement && id && members.value.includes(id) && openId.value !== id) open(id);
    else element.focus({ preventScroll: true });
  }

  /**
   * The oldest note leaves and the page goes on in the next one's window (H14): the cards are drawn into a new scroll area,
   * so where the page was scrolled to, and the field the user was in, would be lost on the way. This notes them, and the
   * function it returns puts them back once the new page has been drawn. It is the page's own state being carried over.
   */
  function keepPlace(leaving: string): () => void {
    const area = scroller.value;
    const top = area?.getBoundingClientRect().top ?? 0;
    // The first card of those that stay that shows at all is the mark: it is to stay where it is on the screen.
    const mark = members.value.filter(id => id !== leaving).map(id => ({ id, rect: slots.get(id)?.getBoundingClientRect() }))
      .find(card => card.rect && card.rect.bottom > top);
    const offset = mark?.rect ? mark.rect.top - top : 0;
    const held = document.activeElement instanceof HTMLElement && cardOf(document.activeElement) ? document.activeElement : null;
    const caret = held instanceof HTMLTextAreaElement || held instanceof HTMLInputElement
      ? { start: held.selectionStart ?? 0, end: held.selectionEnd ?? 0 } : null;
    moving = true;
    return () => {
      moving = false;
      const next = scroller.value;
      const rect = mark ? slots.get(mark.id)?.getBoundingClientRect() : undefined;
      if (next && rect) next.scrollTop += rect.top - next.getBoundingClientRect().top - offset;
      if (held?.isConnected && document.activeElement !== held) {
        focusBack(held);
        if (caret && (held instanceof HTMLTextAreaElement || held instanceof HTMLInputElement)) held.setSelectionRange(caret.start, caret.end);
      }
    };
  }

  return { groups, among, groupOf, rowOf, page, linkFor, forget, dropDestination, focusBack, openId, keepPlace };
}
