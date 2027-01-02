import { computed, defineComponent, h, ref } from "vue";
import { mount, flushPromises, type VueWrapper } from "@vue/test-utils";
import { createI18n } from "vue-i18n";
import { afterEach, describe, expect, it, vi } from "vitest";
import en from "../../i18n/en";
import type { AskRequest, PopupInit } from "../../lib/types";
const mocks = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: mocks.invoke }));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn(async () => () => {}) }));
vi.mock("@tauri-apps/api/window", () => ({ getCurrentWindow: () => ({ setAlwaysOnTop: vi.fn() }) }));
vi.mock("@tauri-apps/api/webview", () => ({ getCurrentWebview: () => ({ onDragDropEvent: async () => () => {} }) }));
vi.mock("@crabnebula/tauri-plugin-drag", () => ({ startDrag: vi.fn() }));
import { usePopupCore, type PopupScope } from "./usePopupCore";

import zh from "../../i18n/zh";

let wrapper: VueWrapper | undefined;
afterEach(() => {
  wrapper?.unmount();
  wrapper = undefined;
  vi.unstubAllGlobals();
  vi.useRealTimers();
  vi.clearAllMocks();
});

async function mountCore(init: PopupInit) {
  vi.stubGlobal("requestAnimationFrame", (f: FrameRequestCallback) => { queueMicrotask(() => f(0)); return 1; });
  vi.stubGlobal("cancelAnimationFrame", vi.fn());
  mocks.invoke.mockImplementation(async (command: string) => {
    if (command === "popup_init") return init;
    if (command === "popup_agent_resolved") return {};
    if (command === "todos_list") return [];
    if (command === "popup_update_state") return { available: false, pending: false };
    return false;
  });
  const scope: PopupScope = {
    requestId: "a", active: ref(true), blocked: computed(() => false), ready: vi.fn(), close: vi.fn(), draft: vi.fn(),
    preview: async () => ({ revision: 1, side: "closed", mainWidth: 560, mainHeight: 620 }),
  };
  const i18n = createI18n({ legacy: false, locale: "en", messages: { en, zh } });
  let ctx!: ReturnType<typeof usePopupCore>;
  wrapper = mount(defineComponent({
    setup() { ctx = usePopupCore(scope); return () => h("div"); },
  }), { global: { plugins: [i18n] } });
  await flushPromises();
  return { ctx, locale: i18n.global.locale };
}

function ask(extras: Partial<AskRequest> = {}): PopupInit {
  return {
    theme: "light", alwaysOnTop: false, sourceName: "the Loop", project: "/work/SampleApp", projectName: "SampleApp",
    language: "en", warm: true,
    interaction: { type: "ask", request: {
      id: "a", isMarkdown: true, selectOnly: false, single: false, outputFormat: "text",
      message: { text: "", files: [] }, questions: [{ message: "Continue?", predefinedOptions: [] }], ...extras,
    } },
  };
}

describe("popup header", () => {
  it.each([
    ["the Loop", "", "", true],
    ["the Loop", "codex", "Codex", true],
    ["Codex", "codex", "Codex", true],
    ["Review", "codex", "Codex", false],
    ["Review", "sample-agent", "sample-agent", false],
  ] as const)("renders %s with agent '%s' across locale changes", async (sourceName, agentKind, label, inline) => {
    const { ctx, locale } = await mountCore({ ...ask(), sourceName, agentKind });
    expect(ctx.agentLabel.value).toBe(label);
    expect(ctx.agentInline.value).toBe(inline);
    expect(ctx.headerPrefix.value).toBe(inline ? "Question from" : "Question from Review");
    locale.value = "zh";
    expect(ctx.headerPrefix.value).toBe(inline ? "Question from" : "来自 Review 的提问");
    expect(ctx.headerSuffix.value).toBe("");
  });

  it("switches units at five seconds, a minute, an hour and a day", async () => {
    const createdAtMs = Date.UTC(2025, 0, 1);
    vi.useFakeTimers({ now: createdAtMs, toFake: ["Date", "setInterval", "clearInterval", "setTimeout", "clearTimeout"] });
    const { ctx, locale } = await mountCore({ ...ask(), createdAtMs });
    const absolute = new Date(createdAtMs).toLocaleString();
    expect(ctx.popupTimeAbs.value).toBe(absolute);
    for (const [seconds, english, chinese] of [
      [4, "just now", "刚刚"], [5, "5s ago", "5 秒前"],
      [59, "59s ago", "59 秒前"], [60, "1m ago", "1 分钟前"],
      [3599, "59m ago", "59 分钟前"], [3600, "1h ago", "1 小时前"],
      [86399, "23h ago", "23 小时前"], [86400, absolute, absolute],
    ] as const) {
      vi.setSystemTime(createdAtMs + (seconds - 1) * 1000);
      vi.advanceTimersByTime(1000);
      locale.value = "en";
      expect(ctx.popupTimeRel.value).toBe(english);
      locale.value = "zh";
      expect(ctx.popupTimeRel.value).toBe(chinese);
    }
  });

  const files = [{ path: "/work/SampleApp/readme.md", name: "readme.md", size: 10, isImage: false }];
  const question = { message: "Continue?", predefinedOptions: [] };
  it.each([
    ["no files", {}, false, false, false],
    ["files alone", { message: { text: " ", files } }, true, true, false],
    ["message with files", { message: { text: "Review", files } }, false, true, true],
    ["multiple questions", { message: { text: "", files }, questions: [question, question] }, false, true, true],
    ["What's next", { message: { text: "", files }, whatsNext: true }, false, true, true],
  ] as const)("places the question for %s", async (_, extras, promoted, description, header) => {
    const { ctx } = await mountCore(ask({ ...extras, questions: "questions" in extras ? [...extras.questions] : [question] }));
    expect(ctx.questionAsMessage.value).toBe(promoted);
    expect(ctx.showDescription.value).toBe(description);
    expect(ctx.showQuestionHeader.value).toBe(header);
    expect(ctx.headerPrefix.value).toBe(description ? "Message from" : "Question from");
  });
});
