import { emit } from "@tauri-apps/api/event";
import type { PopupInit } from "../lib/types";
import { installLiveMock, makeNote, type LiveParams } from "./requestPageLiveMock";

export function installCancelVerificationMock(params: LiveParams, query: URLSearchParams) {
  const language = query.get("lang") === "zh" ? "zh" : "en";
  const createNote = (index: number) => {
    const note = makeNote(index, params);
    if (note.interaction.type !== "ask") throw new Error("Expected note");
    note.interaction.request.questions[0].predefinedOptions[0].text = language === "zh" ? "已收到" : "Received";
    if (language === "zh") note.interaction.request.message.text = `留言 ${index}：回滚脚本和配对接口都已核对。`;
    return note;
  };
  const question = createNote(3);
  question.requestId = "q1";
  if (question.interaction.type !== "ask") throw new Error("Expected question fixture");
  Object.assign(question.interaction.request, {
    id: "q1", async: false, selectOnly: false, annotatable: true,
    message: { text: language === "zh" ? "上线前，请再核对回滚脚本。" : "Before rollout, please verify the rollback script.", files: [] },
    questions: [{ message: language === "zh" ? "下一步怎么做？" : "What should we do next?", predefinedOptions: [] }],
  });
  if (query.has("multi")) question.interaction.request.questions.push({ message: "Who can review it?", predefinedOptions: [] });
  const items = [createNote(1), createNote(2), question];
  installLiveMock(params, { items, createNote, verticalQuestions: query.has("multi") });
  const { __TAURI_INTERNALS__: internals } = window as unknown as {
    __TAURI_INTERNALS__: { invoke: (command: string, args: unknown) => Promise<unknown> };
  };
  const original = internals.invoke;
  const pending = new Map<string, { resolve: () => void; reject: (error: string) => void }>();
  internals.invoke = async (command, args) => {
    if (command === "submit_popup" || command === "cancel_popup") {
      window.__ng.calls.push({ command, args });
      const { requestId } = args as { requestId: string };
      return new Promise<void>((resolve, reject) => { pending.set(requestId, { resolve, reject }); });
    }
    const value = await original(command, args);
    if (command === "popup_init") return { ...(value as PopupInit), language };
    return value;
  };
  Object.assign(window.__ng, {
    settle(id: string, error?: string) {
      const call = pending.get(id)!;
      pending.delete(id);
      if (error) call.reject(error);
      else call.resolve();
    },
    async terminal(id: string) {
      items.splice(items.findIndex(item => item.requestId === id), 1);
      await emit("popup-inbox-terminal", { requestId: id, winner: "popup", ...(id === "q1" ? {} : { completion: "sent" }) });
    },
  });
}
