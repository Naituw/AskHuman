// What the attachment preview panel needs from the window that hosts it. The Popup provides it from its own
// context (createPopupContext); the History window builds one from its preview controller. The panel itself
// never learns which window it is in, only the owner id it reads, previews natively and searches by.
import { inject, provide, type InjectionKey, type Ref } from "vue";
import type { FileAttachment, InlineAssetRef, RemoteAgentRef, TodoRefState } from "../../lib/types";
import type { NativePreviewDispatch } from "./useNativeAttachmentPreview";
import type { RemoteAttachmentVisualState, useAttachments } from "./useAttachments";
import type { AttachmentFindAdapter, FindScope } from "./attachmentFind";
import type { AttachmentAnnotationsController } from "./useAttachmentAnnotations";

type Attachments = ReturnType<typeof useAttachments>;

/** One attachment as the picker behind the preview's file name lists it. */
export interface PreviewListEntry {
  name: string;
  /** The size as the answer's list prints it. */
  size: string;
  /** A thumbnail for an image; the others get a file icon. */
  thumb?: string;
  /** The file is gone: the list says so where it prints the size. */
  missing: boolean;
  /** How many annotations the file carries, which the answer's list shows on a badge. */
  notes: number;
}

export type AttachmentPanelContext = Pick<Attachments,
  | "previewFile" | "previewIndex" | "previewName" | "previewCount" | "previewKey" | "isReplyPreview"
  | "replyPreviewQuestion" | "selectedReplyImage"
  | "showPreview" | "stopPreview" | "openFile" | "openPreviewFile" | "primaryBrowser" | "browserOpening"
  | "browserActionError" | "browserErrorIndex" | "showPreviewMenu" | "revealFile"
  | "panelContent" | "panelLoading" | "panelReadingState" | "readingState"
  | "onAttachmentDragStart" | "previewActionError" | "previewTransition" | "previewLayout"
  | "remoteReadyPaths" | "remoteSaved" | "remoteSavedBannerIndex" | "remoteDownloading" | "remoteDownloadError"
  | "remoteAttachmentState" | "fetchRemoteAttachment" | "downloadRemoteAttachment" | "saveRemoteAttachmentAs"
  | "openRemoteAttachment" | "revealRemoteSaved" | "dismissRemoteSavedNotice"
  | "activeBlock" | "activeBlockId" | "isInlineBlockPreview" | "activateBlock" | "blockMode"
  // A todo the text refers to opens beside it like a block does (docs/message-elements.json, `todo-ref`).
  | "activeTodoId" | "activateTodo"
  // Files the text links to (docs/specs/popup-file-links.md): the panel hides its navigation for them and offers
  // Back, the text routes clicks and draws the selected state.
  | "isLinkedPreview" | "canGoBack" | "goBack" | "activateLink" | "showLinkMenu" | "activeLinkPaths"
> & {
  /** Per-index remote download errors (optional for hosts/mocks that only expose `remoteDownloadError`). */
  remoteErrors?: Readonly<Ref<Readonly<Record<number, string>>>>;
  remoteErrorBannerIndex?: Readonly<Ref<number | null>>;
  dismissRemoteErrorNotice?: () => void;
  /** Owner id of the attachments on show: the request id in a Popup, `history:<entry id>` in History. */
  ownerId: Readonly<Ref<string>>;
  /** Optional calm origin subtitle shown under the file name (e.g. inline session history turn time). */
  previewOriginLabel?: Readonly<Ref<string | null>>;
  /**
   * The attachments, in the order of their indexes, for the picker the file name in the header opens. A host that does not
   * hand them over (History) keeps a plain name; the persistent window needs it because a drawer's scrim hides the answer's own list.
   */
  previewList?: Readonly<Ref<readonly PreviewListEntry[]>>;
  /** Original attachment indices in the order shown by the image and file rows. */
  attachmentVisualOrder?: Readonly<Ref<readonly number[]>>;
  remote?: Readonly<Ref<boolean>>;
  /** True for read-only remote history entries where original files live only on the origin Mac. */
  remoteReadOnly?: Readonly<Ref<boolean>>;
  /** Origin Mac display name when viewing remote content. */
  remoteHostName?: Readonly<Ref<string>>;
  /** Paired remote Mac host id when viewing remote content (empty/absent for local content). */
  remoteHostId?: Readonly<Ref<string>>;
  /**
   * The project the message on show was written for ("" or absent when the host cannot tell). A todo it
   * refers to that sits under another project is shown but not written on (docs/specs/todo-collaboration.md I12).
   */
  ownerProject?: Readonly<Ref<string>>;
  remoteInlineAssets?: Readonly<Ref<ReadonlyMap<string, InlineAssetRef>>>;
  /** Full-resolution `askhuman-image://` URLs keyed by remote `assetId` once cached on this Mac. */
  remoteCachedImageUrls?: Readonly<Ref<Readonly<Record<string, string>>>>;
  /** Visual state (`remote` / `loading` / `ready` / `tooLarge` / `gone`) for a remote `assetId`. */
  remoteAssetStateById?: (assetId: string) => RemoteAttachmentVisualState | null;
  /** Navigate inside the preview panel to a dynamically resolved remote Markdown document image. */
  visitRemoteDocumentImage?: (index: number, file: FileAttachment) => void;
  /** Origin Mac's snapshot of todo ref states (`RequestView.refs`) for a remote popup. */
  remoteTodoRefs?: Readonly<Ref<ReadonlyMap<string, TodoRefState>>>;
  /** Origin Mac's pinned agent session refs (`RequestView.refs`) for a remote popup or session turn. */
  remoteAgentRefs?: Readonly<Ref<ReadonlyMap<string, RemoteAgentRef>>>;
  popupActive: Readonly<Ref<boolean>>;
  /** A window-level overlay is up: the native preview view floats above the page and has to step aside. */
  nativePreviewBlocked: Readonly<Ref<boolean>>;
  submitWithBareEnter: Readonly<Ref<boolean>>;
  dispatchNativePreview?: NativePreviewDispatch;
  registerNativePreviewSync?: (sync: (() => Promise<void>) | null) => void;
  /** In-page find over the preview. A host without it hides the entry point and never turns it on. */
  findSupported: boolean;
  findActive: Readonly<Ref<boolean>>;
  findScope: Readonly<Ref<FindScope>>;
  openFind: (prefillFromSelection?: boolean, target?: FindScope, nativeSelection?: string) => void;
  refreshFind: () => void;
  registerAttachmentFind: (adapter: AttachmentFindAdapter) => void | (() => void);
  /** Optional attachment & image annotations controller (editable in Popup, read-only in History). */
  attachmentAnnotations?: AttachmentAnnotationsController;
  /** File-level actions when previewing a recorded historical reply image on disk (never set for live base64 drafts). */
  replyPreviewFileActions?: {
    available: Readonly<Ref<boolean>>;
    open: () => void;
    showMenu: () => void;
    reveal: () => Promise<void> | void;
    onDragStart: (event: DragEvent) => void;
  };
};

export const AttachmentPanelKey: InjectionKey<AttachmentPanelContext> = Symbol("attachment-panel-ctx");

export function provideAttachmentPanel(ctx: AttachmentPanelContext): AttachmentPanelContext {
  provide(AttachmentPanelKey, ctx);
  return ctx;
}

export function useAttachmentPanelContext(): AttachmentPanelContext {
  const ctx = inject(AttachmentPanelKey);
  if (!ctx) throw new Error("attachment panel context not provided");
  return ctx;
}

/** The context when the window has a panel; a text rendered elsewhere (the Agent console) has none and keeps opening files with the system. */
export function useOptionalAttachmentPanel(): AttachmentPanelContext | null {
  return inject(AttachmentPanelKey, null);
}
