// What a request knows about its note group page. The request keeps its own core while the visit owns the frame.
import type { Ref } from "vue";
import type { PopupDirective } from "../../lib/types";
import type { DiscardSummary } from "./mixedPageCancel";

/** How a note can be sent, or whether its draft is blocked until replies become available again. */
export type NoteAction = "received" | "interject" | "wake" | "unavailable";

/**
 * How one note's send ended (docs/specs/agent-note-groups.md H7): it went; the session needs waking first; the session can
 * no longer take a reply; the note was already handled elsewhere (not a failure); something else went wrong; or it was not
 * the moment (a send of this note is under way already, or a picture is still being read).
 */
export type SubmitResult = "sent" | "needsWake" | "unavailable" | "ended" | "failed" | "skipped";

export type SendIntent =
  | { readonly kind: "answer" }
  | { readonly kind: "armed"; readonly directive: Readonly<PopupDirective> }
  | { readonly kind: "preset"; readonly text: string; readonly directive?: Readonly<PopupDirective> };

/** One note on a passage of a card's text, as the page's footer list shows it. */
export interface GroupAnnotationRow {
  id: number;
  quote: string;
  note: string;
  /** False while the passage cannot be found in the text on screen. */
  anchored: boolean;
}

/** What a card holds and shows, which the page's head, reply slot and footer read (docs/specs/agent-note-groups.md H4, H8, H10). */
interface GroupMemberState {
  discardSummary: Readonly<Ref<Readonly<DiscardSummary>>>;
  discardReady: Readonly<Ref<boolean>>;
  /** Anything this card would send: a reply or a note on a passage. */
  hasContent: Readonly<Ref<boolean>>;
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

export interface NoteCardState extends GroupMemberState {
  replyFilled: Readonly<Ref<boolean>>;
  focusedReplyActivity: Readonly<Ref<"idle" | "editing" | null>>;
  typed: Readonly<Ref<boolean>>;
  action: Readonly<Ref<NoteAction>>;
}

/** How the page reaches one member's core. */
interface GroupMemberPort {
  /**
   * The keys of a modal that is open in this card: the annotation editor or list. Returns true when it took the event, so
   * that nothing else handles it.
   */
  modalKeydown(event: KeyboardEvent): boolean;
  /** Pictures pasted while this card was the target (docs/specs/agent-note-groups.md H11). */
  paste(event: ClipboardEvent, onRefused?: () => void): Promise<void>;
  /** A validated native preview key. Only the window input core accepts it. */
  nativeKeydown(event: KeyboardEvent): boolean;
  /**
   * The keys of this card's attachment pills and picture thumbnails, and of the panel it opened (arrows, Enter, Esc to
   * close). Returns true when it took the event.
   */
  attachmentKey(event: KeyboardEvent): boolean;
  /** What the card holds, for the page's head, reply slot and footer. */
  state: GroupMemberState;
  /** The card's notes on passages: find the passage, edit the note, delete it (the footer's list forwards here). */
  locateNote(id: number): void;
  editNote(id: number): void;
  removeNote(id: number): void;
  /** Dictation: start or stop it in this card's reply, or stop it wherever it is. */
  toggleSpeech(): void;
  stopSpeech(): void;
}

export interface NotePort extends GroupMemberPort {
  kind: "note";
  state: NoteCardState;
  /** Send this note on its own route (acknowledge, interject, wake); `wake` is the user's go-ahead for waking the Agent. */
  submit(wake: boolean): Promise<SubmitResult>;
  /** Sends on a mixed page without authorizing wake or acknowledging over existing content. */
  submitNote(): Promise<SubmitResult>;
  focusReply(): void;
  focusDefaultReply(): void;
  /** Read the focused textarea before its pane changes shape, including when it is docked. */
  replyActivity(element: Element | null): "idle" | "editing" | null;
  /** Whether focus sits on an interactive control inside this note's open composer (e.g. Add Image / Mic). */
  ownsReplyControl(element: Element | null): boolean;
  ownsDockElement(element: EventTarget | null): boolean;
  /** Empty the reply: its words, pictures and files. The notes on passages stay (H5 ⑤). */
  clearReply(): void;
}

export interface AskPort extends GroupMemberPort {
  kind: "ask";
  answersIntent(intent: SendIntent): boolean;
  submitAnswer(intent: SendIntent): Promise<SubmitResult>;
  /** Focus the question's default answer input only if it is already visible (S9: never scroll). */
  focusDefaultIfVisible(): void;
}

export type PageMemberPort = NotePort | AskPort;

/** The page's list of notes on passages: all cards' notes, grouped by card. */
export interface PageAnnotationList {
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
export type NoteMemberAttrs = { "data-note-member": string; "data-sent"?: string };

export function noteMemberOf(node: EventTarget | null): string | null {
  const element = node instanceof Text ? node.parentElement : node instanceof Element ? node : null;
  return element?.closest("[data-note-member]")?.getAttribute("data-note-member") ?? null;
}

/** The control of a reply slot that takes the focus when the field folds (its quiet row, or its bubble's edit button). */
export const REPLY_PRIMARY = "[data-reply-primary]";

export interface PageMemberLink {
  /** This request belongs to the displayed multi-card page. */
  readonly onPage: Readonly<Ref<boolean>>;
  /** This request is one of the displayed page's notes. */
  readonly onNotePage: Readonly<Ref<boolean>>;
  readonly mixedSend: Readonly<Ref<boolean>>;
  readonly mixedPage: Readonly<Ref<boolean>>;
  readonly mixedFinishId: Readonly<Ref<string | null>>;
  canSendPage(intent: SendIntent): boolean;
  sendMixed(intent: SendIntent): void;
  /** Keep the editor open when its full note form becomes a group card during typing. */
  keepFocusedReply(): void;
  /** A core tells the page how to reach it, and takes it back when it goes. */
  register(port: PageMemberPort | null): void;
  /**
   * The representative's window-level key handler passes a modal's keys on to the card the focus is in; the answer says whether
   * one took them. A member's own window-level handlers do nothing on the page: one listener, one handling.
   */
  routeKey(event: KeyboardEvent): boolean;
  /**
   * The representative's send key (⌘↵, or Enter when that sends) was pressed with the page open: with a reply being typed that has
   * words in it, it finishes that reply; otherwise it sends the page (H6).
   */
  sendKey(): void;
  /** Folds an open reply before sending. Mixed pages require focus in the reply and count attachments as content. */
  finishReplyForSend(): boolean;
  /** Esc in the reply field being typed in leaves the field (H5 ④); true when the key was that. */
  escapeKey(event: KeyboardEvent): boolean;
  /**
   * A paste goes to the card being written in, else the newest one (H11); false when the page has no card for it. It
   * hands the event over before it returns: the clipboard is only readable while the event is being dispatched.
   */
  routePaste(event: ClipboardEvent): boolean;
  routeNotePaste(event: ClipboardEvent, onRefused: (title: string) => void): boolean;
  /** The attachment keys go to the card they are for; false when none of them is. */
  routeAttachmentKey(event: KeyboardEvent): boolean;
  routeNativeKey(event: KeyboardEvent): void;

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
  readonly noteList: PageAnnotationList;

  // ---- Dictation: one at a time ----
  /** Route the dictation hotkey. A mixed page falls back to its question when no note reply is focused. */
  routeSpeech(onQuestion: () => void): void;
  /** A card is about to start dictating: the one that was dictating stops first. */
  claimSpeech(id: string): void;
  /** Esc: stop whichever card is dictating; true when one was. */
  stopSpeech(): boolean;
  /** A member whose card is still on screen may have ended during a batch. */
  speechPending(): boolean;
}
