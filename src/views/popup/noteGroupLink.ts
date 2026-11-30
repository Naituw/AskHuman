// What a request knows about the note group page it is on (docs/plans/agent-note-groups.md §1.2). The page is the
// shell's: the oldest note's `PopupView` draws the title bar, the scroll area and the footer, and every member's core
// (the shell's own included) keeps running in its own, hidden `PopupView` and puts its card into a slot of the shell.
import type { Ref } from "vue";
import type { PreviewLayout } from "./useAttachmentPreview";
import type { FindSegment } from "./usePopupFind";

/** How the page reaches one member's core. */
export interface NoteGroupPort {
  /**
   * The keys of a modal that is open in this card: the annotation editor or list. Returns true when it took the event, so
   * that nothing else handles it.
   */
  modalKeydown(event: KeyboardEvent): boolean;
  /** Pictures pasted while this card was the target (docs/specs/agent-note-groups.md H11). */
  paste(event: ClipboardEvent): Promise<void>;
  /** The card's text for in-page find, ids prefixed so that they name this card's elements. */
  findSegments(prefix: string): FindSegment[];
  /**
   * The keys of this card's attachment pills and picture thumbnails, and of the panel it opened (arrows, Enter, Esc to
   * close). Returns true when it took the event.
   */
  attachmentKey(event: KeyboardEvent): boolean;
  /**
   * This card's attachment panel (docs/specs/agent-note-groups.md H17): whether it is open, the layout it was given, and a
   * way to put it away without asking for a layout change (another card is taking the window's one panel over).
   */
  preview: { open: Readonly<Ref<boolean>>; layout: Readonly<Ref<PreviewLayout>>; close(): void };
}

/** The prefix of the `data-find-seg` names of one card's text on a group page. */
export const memberFindPrefix = (id: string) => `${id}:`;

export interface NoteGroupLink {
  /** This request's card is on the group page that is open. */
  readonly onPage: Readonly<Ref<boolean>>;
  /** This request's page is the shell: the one that is shown, and that draws the slots. */
  readonly isShell: Readonly<Ref<boolean>>;
  /** The page's cards, oldest first, the shell's own included. */
  readonly members: Readonly<Ref<readonly string[]>>;
  /** Where this request's card goes: the slot the shell drew for it, once it has. */
  readonly slot: Readonly<Ref<HTMLElement | null>>;
  /** The page's scroll area, which the floating layers and find measure against. */
  readonly scroller: Readonly<Ref<HTMLElement | null>>;
  /** Where the floating layers (annotation button and editor) of every card go. */
  readonly layerHost: Readonly<Ref<HTMLElement | null>>;
  /** The shell hands over the slot it drew for a card, and takes it back when the card goes (only if it is still the one given). */
  setSlot(id: string, el: HTMLElement): void;
  clearSlot(id: string, el: HTMLElement | null): void;
  /** The shell tells the page its scroll area and the element that holds the floating layers; the returned function gives them back. */
  claimPage(scroller: HTMLElement | null, layerHost: HTMLElement | null): () => void;
  /** A core tells the page how to reach it, and takes it back when it goes. */
  register(port: NoteGroupPort | null): void;
  /**
   * The shell's window-level key handler passes a modal's keys on to the card the focus is in; the answer says whether
   * one took them. A member's own window-level handlers do nothing on the page: one listener, one handling.
   */
  routeKey(event: KeyboardEvent): boolean;
  /** The shell's send key (⌘↵, or Enter when that sends) was pressed with the page open. */
  sendKey(event: KeyboardEvent): void;
  /**
   * A paste goes to the card being written in, else the newest one (H11); false when the page has no card for it. It
   * hands the event over before it returns: the clipboard is only readable while the event is being dispatched.
   */
  routePaste(event: ClipboardEvent): boolean;
  /** In-page find over every card, in reading order. */
  findSegments(): FindSegment[];
  /** The layout of the panel that is open on the page (at most one card has one); the shell's grid follows it. */
  readonly previewLayout: Readonly<Ref<PreviewLayout | null>>;
  /** A card is about to open its panel: the window has one, so the card that had it gives it up. */
  openingPreview(id: string): void;
  /** The attachment keys go to the card they are for; false when none of them is. */
  routeAttachmentKey(event: KeyboardEvent): boolean;
}
