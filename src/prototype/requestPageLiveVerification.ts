import { effectScope, watch, type App, type ComponentPublicInstance } from "vue";
import type { PopupContext, PopupContexts } from "../views/popup/context";
import MemberProvider from "../views/popup/MemberProvider.vue";
import { installLiveMock, makeNote, type LiveParams } from "./requestPageLiveMock";

export function installVerificationMock(params: LiveParams, query: URLSearchParams) {
  const held = query.get("hold");
  const heldSubmit = query.get("holdSubmit");
  const controls = query.has("controls");
  let releaseReady!: () => void;
  const ready = new Promise<void>(resolve => { releaseReady = resolve; });
  const pendingSubmit = new Promise<void>(() => {});
  const paragraphs = Number(query.get("paragraphs"));
  const questionCount = Number(query.get("questionCount") ?? 8);
  const createNote = (index: number) => {
    const note = makeNote(index, controls ? { ...params, files: true } : params, index >= 90 ? "other-session" : undefined);
    note.createdAtMs = Date.UTC(2026, 11, 1, 6, index);
    if ((index === 3 || (query.has("mixed") && index === 2)) && note.interaction.type === "ask" && paragraphs) {
      note.interaction.request.message.text += Array.from({ length: paragraphs }, (_, i) =>
        `\n\nReading line ${i + 1}. Regression tests cover the pairing client, including staging and the cache layer.`).join("");
    }
    if (controls && index < 90 && note.interaction.type === "ask") {
      note.interaction.request.message.text += `\n\n[Review note ${index}](https://example.com/note-${index})`;
    }
    return note;
  };
  const createQuestion = (index: number) => {
    const note = createNote(index);
    const id = `q${index}`;
    if (note.interaction.type !== "ask") throw new Error("Expected an ask fixture");
    return { ...note, requestId: id, sequence: 100 + index, interaction: { type: "ask" as const, request: {
      ...note.interaction.request, id, async: false, selectOnly: false, single: false, message: { text: "", files: [] },
      questions: Array.from({ length: questionCount }, (_, i) => ({
        message: questionCount === 1 ? "Ready to proceed?" :
          `Question ${i + 1}. ${"Regression tests cover the pairing client and wait for the result. ".repeat(10)}`,
        predefinedOptions: [{ text: "Proceed", recommended: true }],
      })),
    } } };
  };
  installLiveMock(params, {
    items: query.get("start")!.split(",").map(id => id.startsWith("q") ? createQuestion(Number(id.slice(1))) : createNote(Number(id))),
    createNote,
    createQuestion,
    verticalQuestions: query.has("mixed"),
    waitForInit: id => id === held ? ready : undefined,
    waitForSubmit: id => id === heldSubmit ? pendingSubmit : undefined,
    todos: controls ? [{ id: "verify-todo", text: "核对回滚脚本", createdAtMs: Date.UTC(2026, 11, 1) }] : [],
  });
  Object.assign(window.__ng, { releaseReady });
}

export function observeMembers(app: App) {
  const members = new Map<string, { ctx: PopupContext; count: number; stop: () => void }>();
  const changes: { id: string; value: string }[] = [];
  const scroll: { id: string; source: "layout" | "onScroll"; top: number }[] = [];
  function context(vm: ComponentPublicInstance) {
    return vm.$.type === MemberProvider ? (vm.$props as { contexts: PopupContexts }).contexts.ctx : null;
  }
  function readCommitted(id: string) {
    return members.get(id)!.ctx.inputByQ.value[0] ?? "";
  }
  app.mixin({
    mounted() {
      const ctx = context(this);
      if (!ctx) return;
      const id = ctx.popupRequestId.value;
      const entry = members.get(id);
      if (entry) {
        entry.count++;
        return;
      }
      const scope = effectScope(true);
      scope.run(() => watch(() => ctx.inputByQ.value[0] ?? "", value => changes.push({ id, value }), { flush: "sync" }));
      const { onScroll, syncContentScrollTop } = ctx;
      ctx.onScroll = event => {
        scroll.push({ id, source: "onScroll", top: (event.target as HTMLElement).scrollTop });
        onScroll(event);
      };
      ctx.syncContentScrollTop = top => {
        scroll.push({ id, source: "layout", top });
        syncContentScrollTop(top);
      };
      members.set(id, { ctx, count: 1, stop: () => {
        scope.stop();
        ctx.onScroll = onScroll;
        ctx.syncContentScrollTop = syncContentScrollTop;
      } });
    },
    beforeUnmount() {
      const ctx = context(this);
      if (!ctx) return;
      const id = ctx.popupRequestId.value;
      const entry = members.get(id)!;
      if (--entry.count === 0) {
        entry.stop();
        members.delete(id);
      }
    },
  });
  Object.assign(window.__ng, {
    readCommitted, changes, scroll,
    readState: (id: string) => {
      const { ctx } = members.get(id)!;
      return {
        model: readCommitted(id), openId: ctx.pageLink?.openId.value ?? null,
        current: ctx.current.value, allViewed: ctx.allViewed.value, scrolled: ctx.scrolled.value,
        owner: ctx.composerOwnerQ.value, docked: ctx.dockedComposerQ.value,
      };
    },
  });
}
