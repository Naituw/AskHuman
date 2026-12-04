import type { PopupInit } from "../lib/types";
import { installLiveMock, makeNote, type LiveParams } from "./requestPageLiveMock";

export function installDropVerificationMock(params: LiveParams, query: URLSearchParams) {
  const language = query.get("lang") === "zh" ? "zh" : "en";
  const zh = language === "zh";
  const [note, ask, other] = [makeNote(1, params), makeNote(2, params), makeNote(3, params, "other-session")];
  if (note.interaction.type !== "ask" || ask.interaction.type !== "ask") throw new Error("Expected drop fixtures");
  note.interaction.request.message.text = zh ? "已核对配对接口的超时分支。" : "I checked the pairing timeout.";
  note.agentSessionTitle = zh ? "核对配对接口" : "Review the pairing API";
  ask.agentSessionTitle = note.agentSessionTitle;
  if (!query.has("notesOnly")) {
    ask.requestId = "q1";
    const request = ask.interaction.request;
    request.id = "q1";
    request.async = false;
    request.selectOnly = query.has("strict");
    request.message.text = "";
    request.questions = (zh ? ["先核对什么？", "如何处理旧连接？", "把验证报告放在哪里？"]
      : ["What should we check first?", "How should we handle existing connections?", "Where should the verification report go?"])
      .map(message => ({ message, predefinedOptions: request.selectOnly ? [{ text: zh ? "用默认方案" : "Use the default", recommended: false }] : [] }));
  }
  installLiveMock(params, { items: [note, ask, other], verticalQuestions: true });
  const internals = (window as unknown as { __TAURI_INTERNALS__: {
    invoke: (command: string, args: unknown) => Promise<unknown>;
  } }).__TAURI_INTERNALS__;
  const invoke = internals.invoke;
  internals.invoke = async (command, args) => {
    const value = await invoke(command, args);
    return command === "popup_init" ? { ...(value as PopupInit), language } : value;
  };
}
