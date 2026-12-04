import type { PopupInit } from "../lib/types";
import { installLiveMock, makeNote, type LiveParams } from "./requestPageLiveMock";

export function installFooterVerificationMock(params: LiveParams, query: URLSearchParams) {
  const language = query.get("lang") === "zh" ? "zh" : "en";
  const zh = language === "zh";
  const flow = query.get("flow");
  const slow = query.has("slow");
  const members = query.get("members");
  const make = (index: number) => {
    const note = makeNote(index, params);
    note.createdAtMs = new Date(2026, 11, 2, 14, 14 + index * 6).getTime();
    note.agentSessionTitle = zh ? "核对配对接口的超时处理" : "Review the pairing timeout";
    if (note.interaction.type !== "ask") throw new Error("Expected note fixture");
    note.interaction.request.message.text = index === 1
      ? (zh ? "收到，我先把配对接口的超时分支理了一遍，再回头看重试。" : "I checked the pairing timeout. I will review the retries next.")
      : (zh ? "为避免重复扣费，已去掉自动重试，只在幂等的 GET 上保留。" : "The retry was removed to avoid double billing. Only idempotent GET requests still retry.");
    if (query.has("long")) {
      const paragraph = note.interaction.request.message.text;
      note.interaction.request.message.text = Array.from({ length: 10 }, (_, i) => `${i + 1}. ${paragraph}`).join("\n\n");
    }
    return note;
  };
  const question = () => {
    const item = make(3);
    item.requestId = "q1";
    if (item.interaction.type !== "ask") throw new Error("Expected question fixture");
    Object.assign(item.interaction.request, {
      id: "q1", async: false, annotatable: true, selectOnly: query.has("strict"),
      message: {
        text: query.has("noMessage") ? "" : zh ? "如果需要重试 POST 请求，我们可以先加一个幂等键。"
          : "We can add an idempotency key to the POST request before enabling retries.",
        files: [],
      },
      questions: [
        { message: zh ? "要现在加幂等键吗？" : "Add the idempotency key now?", predefinedOptions: [
          { text: zh ? "这一轮加上" : "Include it in this change", recommended: true },
        ] },
        ...(flow ? [{ message: "How should we validate the change?", predefinedOptions: [] }] : []),
      ],
    });
    return item;
  };
  let settleInit!: (error?: string) => void;
  const heldInit = new Promise<void>((resolve, reject) => {
    settleInit = error => { if (error) reject(new Error(error)); else resolve(); };
  });
  let settleSubmit!: (error: string) => void;
  const heldSubmit = new Promise<void>((_, reject) => { settleSubmit = error => reject(error); });
  installLiveMock(params, {
    items: members === "question" ? [question()]
      : slow || members === "notes" ? [make(1), make(2)] : [make(1), make(2), question()],
    createNote: make,
    createQuestion: question,
    verticalQuestions: flow === "vertical",
    waitForInit: id => slow && id === "q1" ? heldInit : undefined,
    waitForSubmit: id => id === "n1" ? heldSubmit : undefined,
  });
  const { __TAURI_INTERNALS__: internals } = window as unknown as {
    __TAURI_INTERNALS__: { invoke: (command: string, args: unknown) => Promise<unknown> };
  };
  const invoke = internals.invoke;
  internals.invoke = async (command, args) => {
    const value = await invoke(command, args);
    if (command === "popup_init") {
      const init = value as PopupInit;
      return { ...init, language, popupSubmitKey: query.has("bareEnter") ? "enter" : init.popupSubmitKey };
    }
    if (command === "popup_inbox_layout" && innerWidth <= 420) {
      return { ...(value as object), sidebarWidth: 120, mainWidth: 294, mainHeight: innerHeight };
    }
    return value;
  };
  Object.assign(window.__ng, { settleInit, settleSubmit });
}
