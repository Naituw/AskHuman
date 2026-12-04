import type { PopupInit } from "../lib/types";
import { installLiveMock, makeNote, type LiveParams } from "./requestPageLiveMock";

export function installAppearanceVerificationMock(params: LiveParams, query: URLSearchParams) {
  const language = query.get("lang") === "en" ? "en" : "zh";
  const english = language === "en";
  const make = (index: number) => {
    const note = makeNote(index, params);
    note.createdAtMs = new Date(2026, 11, 2, 14, 14 + index * 6).getTime();
    note.agentSessionTitle = english ? "Review the pairing timeout" : "核对配对接口的超时处理";
    if (note.interaction.type !== "ask") throw new Error("Expected note fixture");
    note.interaction.request.message.text = index === 1
      ? (english ? "I checked the **PairingClient** timeout path. I will review the retries next." : "收到，我先把 **PairingClient** 的超时分支理了一遍，再回头看重试。")
      : (english ? "The retry was removed to avoid double billing. Only idempotent GET requests still retry." : "为避免重复扣费，已去掉自动重试，只在幂等的 GET 上保留。");
    return note;
  };
  const question = () => {
    const note = make(3);
    note.requestId = "q1";
    note.createdAtMs = new Date(2026, 11, 2, 14, 31).getTime();
    if (note.interaction.type !== "ask") throw new Error("Expected ask fixture");
    Object.assign(note.interaction.request, {
      id: "q1", async: false, selectOnly: true,
      message: { text: english ? "The current behavior is intentional. We can add an idempotency key to `POST /pair` if you want to retry." : "现在的行为是有意的。如果希望 `POST /pair` 能重试，可以给它加幂等键。", files: [] },
      questions: [{
        message: english ? "Add the idempotency key now?" : "要现在加幂等键吗？",
        predefinedOptions: [
          { text: english ? "Include it in this change" : "加，这一轮一起做掉", recommended: true },
          { text: english ? "Make it a separate change" : "加，但单独开一个改动", recommended: false },
        ],
      }],
    });
    return note;
  };
  const slow = query.has("slow");
  let release!: () => void;
  const held = new Promise<void>(resolve => { release = resolve; });
  installLiveMock(params, {
    items: slow ? [make(1), make(2)] : [make(1), make(2), question()],
    createNote: make,
    createQuestion: question,
    waitForInit: id => slow && id === "q1" ? held : undefined,
  });
  const { __TAURI_INTERNALS__: internals } = window as unknown as {
    __TAURI_INTERNALS__: { invoke: (command: string, args: unknown) => Promise<unknown> };
  };
  const invoke = internals.invoke;
  internals.invoke = async (cmd, args) => {
    const value = await invoke(cmd, args);
    if (cmd === "popup_init") return { ...(value as PopupInit), language };
    if (cmd === "popup_inbox_layout" && query.has("mini")) return { ...(value as object), sidebarWidth: 320 };
    if (cmd === "popup_inbox_layout" && window.innerWidth <= 420) {
      return { ...(value as object), sidebarWidth: 120, mainWidth: 294, mainHeight: window.innerHeight };
    }
    return value;
  };
  Object.assign(window.__ng, { release });
}
