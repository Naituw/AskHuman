import { computed, inject, provide, type InjectionKey } from "vue";
import { usePopupCore, type PopupScope } from "./usePopupCore";
import { provideAttachmentPanel, type AttachmentPanelContext } from "./attachmentPanelContext";

export function createPopupContexts(scope?: PopupScope) {
  const ctx = usePopupCore(scope);
  // The attachment preview panel is shared with the History window and only sees this narrower view of the context.
  const attachmentPanel: AttachmentPanelContext = {
    ...ctx,
    ownerId: computed(() => ctx.request.value?.id ?? ""),
    // The answer's list of attachments, for the picker behind the preview's file name.
    previewList: computed(() => ctx.attachments.value.map((file, index) => ({
      name: file.name,
      size: ctx.formatBytes(file.size),
      thumb: ctx.thumbs.value[file.path],
      missing: ctx.isRemote.value ? ctx.remoteAttachmentState(index) === "gone" : ctx.missing.value.has(file.path),
      notes: ctx.attachmentAnnotations.countForAttachment(index, file.path),
    }))),
    // On a remote popup, map the origin repo to this Mac's synced todo project key so TodoRefPanel recognizes same-project todos.
    ownerProject: computed(() => (ctx.isRemote.value ? (ctx.remoteTodosProject.value ?? "") : ctx.projectPath.value)),
    remote: ctx.isRemote,
    remoteHostId: ctx.remoteHostId,
    remoteInlineAssets: ctx.remoteInlineAssets,
    remoteHostName: ctx.remoteHostName,
    remoteCachedImageUrls: ctx.remoteCachedImageUrls,
    remoteAssetStateById: ctx.remoteAssetStateById,
    visitRemoteDocumentImage: ctx.visitRemoteDocumentImage,
    remoteTodoRefs: ctx.remoteTodoRefs,
    remoteAgentRefs: ctx.remoteAgentRefs,
    findSupported: true,
    findActive: computed(() => ctx.find.value.findActive.value),
    findScope: computed(() => ctx.find.value.findScope.value),
    openFind: (...args) => ctx.find.value.openFind(...args),
  };
  return { ctx, attachmentPanel };
}

export type PopupContexts = ReturnType<typeof createPopupContexts>;
export type PopupContext = PopupContexts["ctx"];

export interface PopupMemberEntry {
  id: string;
  contexts: PopupContexts;
  scope?: PopupScope;
}

export function providePopupContexts({ ctx, attachmentPanel }: PopupContexts) {
  provide(PopupCtxKey, ctx);
  provideAttachmentPanel(attachmentPanel);
}

export function createPopupContext(scope?: PopupScope) {
  const contexts = createPopupContexts(scope);
  providePopupContexts(contexts);
  return contexts.ctx;
}

export const PopupCtxKey: InjectionKey<PopupContext> = Symbol("popup-ctx");

export function usePopupContext(): PopupContext {
  const ctx = inject(PopupCtxKey);
  if (!ctx) throw new Error("popup context not provided");
  return ctx;
}
