// What a request knows about the note group page it is on (docs/plans/agent-note-groups.md §1.2). The page is the
// shell's: the oldest note's `PopupView` draws the title bar, the scroll area and the footer, and every member's core
// (the shell's own included) keeps running in its own, hidden `PopupView` and puts its card into a slot of the shell.
import type { Ref } from "vue";
import type { PreviewLayout } from "./useAttachmentPreview";
import type { FindSegment } from "./usePopupFind";

/** What sending a note does: acknowledge it, interject the reply into the running turn, or wake the Agent (agent-notes.md D6). */
export type NoteAction = "received" | "interject" | "wake";

/**
 * How one note's send ended (docs/specs/agent-note-groups.md H7): it went; the session needs waking first; the session can
 * no longer take a reply; the note was already handled elsewhere (not a failure); something else went wrong; or it was not
 * the moment (a send of this note is under way already, or a picture is still being read).
 */
export type SubmitResult = "sent" | "needsWake" | "unavailable" | "ended" | "failed" | "skipped";

/** Where the caret, or the selection, is in a text field. */
export interface Caret {
  start: number;
  end: number;
}

/** One note on a passage of a card's text, as the page's footer list shows it. */
export interface GroupAnnotationRow {
  id: number;
  quote: string;
  note: string;
  /** False while the passage cannot be found in the text on screen. */
  anchored: boolean;
}

/** What a card holds and shows, which the page's head, reply slot and footer read (docs/specs/agent-note-groups.md H4, H8, H10). */
export interface NoteGroupCardState {
  /** A reply is typed: words, a picture or a file. A note on a passage is another kind of content (`hasContent`). */
  replyFilled: Readonly<Ref<boolean>>;
  /** The reply has words in it (not only pictures or files). */
  typed: Readonly<Ref<boolean>>;
  /** Anything this card would send: a reply or a note on a passage. */
  hasContent: Readonly<Ref<boolean>>;
  /** What sending this card alone does. */
  action: Readonly<Ref<NoteAction>>;
  /** The card is being sent. */
  submitting: Readonly<Ref<boolean>>;
  /** A picture the card holds is still being read. */
  picturesPending: Readonly<Ref<boolean>>;
  /** This card's notes on passages, in reading order; the number a row shows is its place in this list (H10). */
  notes: Readonly<Ref<readonly GroupAnnotationRow[]>>;
  /** What names this card in a list: its time, and the opening of its text. */
  heading: Readonly<Ref<{ time: string; excerpt: string }>>;
  /** This card's dictation is on. */
  listening: Readonly<Ref<boolean>>;
  /** An annotation editor or list of this card is open. */
  modal: Readonly<Ref<boolean>>;
}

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
  /** What the card holds, for the page's head, reply slot and footer. */
  state: NoteGroupCardState;
  /** Send this note on its own route (acknowledge, interject, wake); `wake` is the user's go-ahead for waking the Agent. */
  submit(wake: boolean): Promise<SubmitResult>;
  /** Put the caret in this card's reply field: where it was (`caret`), else at the end of what it holds. The field is on screen by now. */
  focusReply(caret?: Caret): void;
  /** Empty the reply: its words, pictures and files. The notes on passages stay (H5 ⑤). */
  clearReply(): void;
  /** The card's notes on passages: find the passage, edit the note, delete it (the footer's list forwards here). */
  locateNote(id: number): void;
  editNote(id: number): void;
  removeNote(id: number): void;
  /** Dictation: start or stop it in this card's reply, or stop it wherever it is. */
  toggleSpeech(): void;
  stopSpeech(): void;
  /** A find key pressed in the attachment panel this card opened: the card's own find takes it. True when it did. */
  findKey(event: KeyboardEvent): boolean;
}

/** The page's list of notes on passages: all cards' notes, grouped by card. */
export interface NoteGroupNoteList {
  /** Every card that has notes, oldest first. */
  groups: Readonly<Ref<ReadonlyArray<{ id: string; heading: { time: string; excerpt: string }; notes: readonly GroupAnnotationRow[] }>>>;
  /** All the notes of the page. */
  count: Readonly<Ref<number>>;
  open: Readonly<Ref<boolean>>;
  /** The highlighted row, counted over every card's notes in order. */
  index: Ref<number>;
  toggle(): void;
  close(restoreFocus?: boolean): void;
  locate(id: string, note: number): void;
  edit(id: string, note: number): void;
  remove(id: string, note: number): void;
}

export const memberFindPrefix = (id: string) => `${id}:`;

export function noteMemberOf(node: EventTarget | null): string | null {
  const element = node instanceof Text ? node.parentElement : node instanceof Element ? node : null;
  return element?.closest("[data-note-member]")?.getAttribute("data-note-member") ?? null;
}

/** The control of a reply slot that takes the focus when the field folds (its quiet row, or its bubble's edit button). */
export const REPLY_PRIMARY = "[data-reply-primary]";

export interface NoteGroupLink {
  /** This request's card is on the group page that is open. */
  readonly onPage: Readonly<Ref<boolean>>;
  /** This request's page is the shell: the one that is shown, and that draws the slots. */
  readonly isShell: Readonly<Ref<boolean>>;
  /** The page's cards, oldest first, the shell's own included. A note that has just arrived is one once its page is ready. */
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
  /**
   * The shell's send key (⌘↵, or Enter when that sends) was pressed with the page open: with a reply being typed that has
   * words in it, it finishes that reply; otherwise it sends the page (H6).
   */
  sendKey(): void;
  /** Esc in the reply field being typed in leaves the field (H5 ④); true when the key was that. */
  escapeKey(event: KeyboardEvent): boolean;
  /**
   * A paste goes to the card being written in, else the newest one (H11); false when the page has no card for it. It
   * hands the event over before it returns: the clipboard is only readable while the event is being dispatched.
   */
  routePaste(event: ClipboardEvent): boolean;
  /** In-page find over every card, in reading order. */
  findSegments(): FindSegment[];
  /** A find key pressed in an attachment panel that another card opened goes to that card; true when it took the key. */
  routeFindKey(event: KeyboardEvent): boolean;
  /** The layout of the panel that is open on the page (at most one card has one); the shell's grid follows it. */
  readonly previewLayout: Readonly<Ref<PreviewLayout | null>>;
  /** A card is about to open its panel: the window has one, so the card that had it gives it up. */
  openingPreview(id: string): void;
  /** The attachment keys go to the card they are for; false when none of them is. */
  routeAttachmentKey(event: KeyboardEvent): boolean;

  // ---- The reply slots (docs/specs/agent-note-groups.md H5) ----
  /** The card whose reply field is open, if any: one at a time. */
  readonly openId: Readonly<Ref<string | null>>;
  /** Open a card's reply field and put the caret in it; the field that was open gives way. */
  open(id: string): void;
  /** The focus left a card's reply field (or Esc was pressed in it): it folds into a bubble if it holds something, else back to the quiet row. */
  leave(id: string): void;
  /** "Done" on a reply: the reply is finished and waits for the page to be sent. */
  finish(id: string): void;
  /** The cross on a waiting reply: its words, pictures and files go. */
  clear(id: string): void;
  /** The check on a card that holds nothing: just this note is received (H4). */
  acknowledge(id: string): void;

  // ---- The footer (H8) ----
  /** What the footer's button does to the page: the heaviest of the cards that hold something (wake > interject > acknowledge). */
  readonly action: Readonly<Ref<NoteAction>>;
  /** Some card is being sent, or a picture is being read: the button waits. */
  readonly busy: Readonly<Ref<boolean>>;
  /** Some card is being sent: the button says so. */
  readonly sending: Readonly<Ref<boolean>>;
  /** The footer's button was pressed: send the whole page, whatever is being typed included (H6 ③). */
  sendPage(): void;
  /** The cards whose note has gone while the page waits for the rest: they are drawn as done. */
  readonly sent: Readonly<Ref<ReadonlySet<string>>>;
  /** The wake confirmation is open: one question for the whole page (H9). */
  readonly wakeOpen: Readonly<Ref<boolean>>;
  dismissWake(): void;
  confirmWake(): void;
  /** The send key sits on the reply field's "Done" (a reply with something in it is being typed), not on the footer's button (G8). */
  readonly keyOnFinish: Readonly<Ref<boolean>>;
  /** The notes on passages of the whole page, for the footer's chip and its list. */
  readonly noteList: NoteGroupNoteList;

  // ---- Dictation: one at a time ----
  /** The dictation hotkey was pressed: it goes to the card the focus is in, else the one being typed in, else the newest. */
  routeSpeech(): void;
  /** A card is about to start dictating: the one that was dictating stops first. */
  claimSpeech(id: string): void;
  /** Esc: stop whichever card is dictating; true when one was. */
  stopSpeech(): boolean;
}
