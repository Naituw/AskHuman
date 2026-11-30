// The note group page's controller (docs/plans/agent-note-groups.md §1.2): which requests form a group, which group's page is
// open, and how the shell reaches the members' cores. It belongs to the inbox, not to any one request: the member that
// is the shell can change (the oldest note leaves) while the page stays.
import { computed, shallowReactive, shallowRef, type Ref } from "vue";
import type { PopupInboxRequest } from "../../lib/types";
import { memberFindPrefix, type NoteGroupLink, type NoteGroupPort } from "./noteGroupLink";
import { groupNotes, noteGroupsStage, type NoteGroup } from "./noteGroups";

export function useNoteGroup(deps: {
  requests: Readonly<Ref<readonly PopupInboxRequest[]>>;
  /** The request whose page is shown: a group's page is shown as its anchor's. */
  active: Readonly<Ref<string | null>>;
  /** The window is open (not the small list). */
  expanded: Readonly<Ref<boolean>>;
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

  const slots = shallowReactive(new Map<string, HTMLElement>());
  const scroller = shallowRef<HTMLElement | null>(null);
  const layerHost = shallowRef<HTMLElement | null>(null);
  // Reactive, because the page's panel follows whichever cards have registered.
  const ports = shallowReactive(new Map<string, NoteGroupPort>());
  const links = new Map<string, NoteGroupLink>();
  /** The layout of the panel that is open on the page: the window has one panel, and the shell's grid is drawn for it. */
  const previewLayout = computed(() => {
    for (const member of page.value?.members ?? []) {
      const preview = ports.get(member)?.preview;
      if (preview?.open.value) return preview.layout.value;
    }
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

  function linkFor(id: string): NoteGroupLink {
    let link = links.get(id);
    if (link) return link;
    link = {
      onPage: computed(() => page.value?.members.includes(id) === true),
      isShell: computed(() => page.value?.anchor === id),
      members: computed(() => page.value?.members ?? []),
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
      // At most one card has a modal open (an annotation editor or list); each judges for itself whether the key is its own.
      routeKey: event => (page.value?.members ?? []).some(member => ports.get(member)?.modalKeydown(event) === true),
      // P0 stand-in: the real handling (finish the reply being written, or send the page) comes with the reply slots.
      sendKey: event => { console.debug("[note-group] send key", cardOf(event.target) ?? "page"); },
      routePaste: event => {
        const members = page.value?.members ?? [];
        const target = cardOf(document.activeElement) ?? cardOf(event.target) ?? members[members.length - 1];
        const port = target ? ports.get(target) : undefined;
        if (!port) return false;
        void port.paste(event);
        return true;
      },
      findSegments: () => (page.value?.members ?? []).flatMap(member => ports.get(member)?.findSegments(memberFindPrefix(member)) ?? []),
      previewLayout,
      openingPreview: opener => {
        for (const member of page.value?.members ?? []) if (member !== opener) ports.get(member)?.preview.close();
      },
      routeAttachmentKey: event => (page.value?.members ?? []).some(member => ports.get(member)?.attachmentKey(event) === true),
    };
    links.set(id, link);
    return link;
  }

  /** A request that left: its link goes; its core and its card take themselves off the page as they unmount. */
  function forget(id: string) {
    links.delete(id);
  }

  return { groups, among, groupOf, rowOf, page, linkFor, forget, dropDestination };
}
