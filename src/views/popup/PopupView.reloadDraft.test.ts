import { computed, ref } from "vue";
import { flushPromises, mount, type VueWrapper } from "@vue/test-utils";
import { createI18n } from "vue-i18n";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import en from "../../i18n/en";
import type { ImageAttachment, PopupInit, ReloadCardSnapshot, ReloadDraftPayload } from "../../lib/types";
import type { PopupScope, usePopupCore } from "./usePopupCore";

const mocks = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: mocks.invoke, convertFileSrc: (path: string) => path }));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn(async () => () => {}) }));
vi.mock("@tauri-apps/api/window", () => ({ getCurrentWindow: () => ({ setAlwaysOnTop: vi.fn() }) }));
vi.mock("@tauri-apps/api/webview", () => ({ getCurrentWebview: () => ({ onDragDropEvent: async () => () => {} }) }));
vi.mock("@crabnebula/tauri-plugin-drag", () => ({ startDrag: vi.fn() }));
import PopupView from "../PopupView.vue";

if (typeof globalThis.CSS === "undefined") {
  (globalThis as unknown as { CSS: { escape: (s: string) => string } }).CSS = {
    escape: (s: string) => s.replace(/[^a-zA-Z0-9_-]/g, (c) => `\\${c}`),
  };
}

const base = {
  theme: "light",
  alwaysOnTop: false,
  sourceName: "Codex",
  project: "/project",
  projectName: "project",
  language: "en",
  warm: true,
};
const MESSAGE = "The migration drops three **indexes** and rewrites the cache layer.";
const png = (name: string): ImageAttachment => ({
  data: "data:image/png;base64,iVBORw0KGgo=",
  mediaType: "image/png",
  filename: name,
});

function askInit(id: string): PopupInit {
  return {
    ...base,
    interaction: {
      type: "ask",
      request: {
        id,
        isMarkdown: true,
        selectOnly: false,
        single: false,
        outputFormat: "text",
        annotatable: true,
        message: { text: MESSAGE, files: [] },
        questions: [
          {
            message: "Which one should I take?",
            predefinedOptions: [
              { text: "Yes", recommended: false },
              { text: "No", recommended: false },
            ],
          },
          { message: "Anything else?", predefinedOptions: [] },
        ],
      },
    },
  } as PopupInit;
}

function confirmInit(id: string): PopupInit {
  return {
    ...base,
    interaction: {
      type: "confirm",
      request: {
        id,
        title: "Run command?",
        context: [],
        detail: { summary: "Needed", bodyMd: "`cargo test`" },
        choices: [
          { id: "allow", label: "Allow once", description: "", role: "primary" },
          { id: "deny", label: "Deny", description: "", role: "destructive" },
        ],
        presentation: {
          type: "singleSelectSubmit",
          input: {
            id: "comment",
            visibleWhenActionId: "deny",
            label: "Reason",
            placeholder: "Optional note",
            maxChars: 500,
          },
          submitLabel: "Submit",
        },
        dismissActionId: "deny",
        createdAtMs: 1,
        expiresAtMs: 2,
      },
    },
  } as PopupInit;
}

describe("PopupView lossless reload draft handoff", () => {
  const wrappers: VueWrapper[] = [];
  let interaction: () => PopupInit;
  let handoffDraft: (requestId: string) => Promise<ReloadDraftPayload | null>;
  let reader: (() => ReloadCardSnapshot | null) | null = null;

  beforeEach(() => {
    vi.clearAllMocks();
    reader = null;
    interaction = () => askInit("req-ask");
    handoffDraft = async () => null;
    vi.useFakeTimers({ toFake: ["Date"] });
    vi.stubGlobal("requestAnimationFrame", (f: FrameRequestCallback) => {
      queueMicrotask(() => f(0));
      return 1;
    });
    vi.stubGlobal("cancelAnimationFrame", vi.fn());
    vi.stubGlobal(
      "IntersectionObserver",
      class {
        observe() {}
        unobserve() {}
        disconnect() {}
        takeRecords() {
          return [];
        }
      },
    );
    Range.prototype.getBoundingClientRect = () =>
      ({
        x: 100,
        y: 120,
        left: 100,
        top: 120,
        right: 220,
        bottom: 140,
        width: 120,
        height: 20,
        toJSON: () => ({}),
      }) as DOMRect;
    mocks.invoke.mockImplementation(async (command: string, args: Record<string, unknown> = {}) => {
      switch (command) {
        case "popup_init":
          return interaction();
        case "popup_reload_draft_take":
          return handoffDraft(String(args.requestId));
        case "popup_draft_claim":
          return null;
        case "popup_agent_resolved":
          return {};
        case "popup_update_state":
          return { available: false, pending: false };
        case "speech_available":
          return false;
        case "todos_list":
          return [];
        default:
          return false;
      }
    });
  });

  afterEach(() => {
    wrappers.splice(0).forEach((w) => {
      try {
        w.unmount();
      } catch {
        /* already unmounted */
      }
    });
    document.body.innerHTML = "";
    vi.useRealTimers();
    vi.unstubAllGlobals();
  });

  async function openCard(requestId: string, reloaded: boolean) {
    const scope: PopupScope = {
      requestId,
      active: computed(() => true),
      blocked: computed(() => false),
      pin: ref(null),
      layout: ref(null),
      ready: vi.fn(),
      close: vi.fn(),
      preview: vi.fn(async () => ({ revision: 1, mainWidth: 560, mainHeight: 620, side: "closed" as const })),
      draft: vi.fn(),
      reloaded: ref(reloaded),
      reloadReader: (fn) => {
        reader = fn;
      },
    };
    const wrapper = mount(PopupView, {
      props: { scope },
      attachTo: document.body,
      global: { plugins: [createI18n({ legacy: false, locale: "en", messages: { en } })] },
    });
    wrappers.push(wrapper);
    await flushPromises();
    return {
      wrapper,
      core: (wrapper.vm as unknown as { ctx: ReturnType<typeof usePopupCore> }).ctx,
    };
  }

  it("restores Ask drafts silently without cancelled-ask banner and exposes full state via reloadReader", async () => {
    handoffDraft = async () => ({
      kind: "ask",
      answers: [
        {
          selectedOptions: ["Yes"],
          userInput: "keep this text",
          images: [png("shot.png")],
          files: ["/tmp/spec.md"],
        },
        { selectedOptions: [], userInput: "second question note", images: [], files: [] },
      ],
      annotations: [{ quote: "three indexes", note: "verify impact" }],
      missingImages: 0,
      currentQuestion: 1,
      todoChosenIds: ["todo-42"],
      directive: { kind: "away", scope: "global", note: "brb" },
    });

    const { core } = await openCard("req-ask", true);
    expect(core.chosenByQ.value[0]).toEqual(["Yes"]);
    expect(core.inputByQ.value).toEqual(["keep this text", "second question note"]);
    expect(core.imagesByQ.value[0]).toHaveLength(1);
    expect(core.replyFilesByQ.value[0]).toEqual([{ path: "/tmp/spec.md", name: "spec.md" }]);
    expect(core.current.value).toBe(1);
    expect(core.draftNotice.value).toBeNull();
    // Cancelled-ask draft claim is skipped once reload handoff succeeds.
    expect(mocks.invoke.mock.calls.filter(([cmd]) => cmd === "popup_draft_claim")).toEqual([]);

    const captured = reader?.();
    expect(captured?.kind).toBe("ask");
    if (captured?.kind === "ask") {
      expect(captured.state.answers[0]?.userInput).toBe("keep this text");
      expect(captured.state.answers[1]?.userInput).toBe("second question note");
      expect(captured.state.currentQuestion).toBe(1);
      expect(captured.state.todoChosenIds).toEqual(["todo-42"]);
      expect(captured.state.directive).toEqual({ kind: "away", scope: "global", note: "brb" });
    }
  });

  it("restores Confirm choice and comment on reload and captures them via reloadReader", async () => {
    interaction = () => confirmInit("req-confirm");
    handoffDraft = async () => ({
      kind: "confirm",
      choiceIndex: 1,
      variantLevel: 0,
      comment: "wait for staging check",
    });

    const { core } = await openCard("req-confirm", true);
    expect(core.confirmChoiceIndex.value).toBe(1);
    expect(core.confirmComment.value).toBe("wait for staging check");

    const captured = reader?.();
    expect(captured).toEqual({
      kind: "confirm",
      state: {
        choiceIndex: 1,
        variantLevel: 0,
        comment: "wait for staging check",
      },
    });
  });

  it("does not invoke popup_reload_draft_take during ordinary non-reload launches", async () => {
    await openCard("req-ask", false);
    expect(mocks.invoke.mock.calls.filter(([cmd]) => cmd === "popup_reload_draft_take")).toEqual([]);
  });

  it("shows optional confirm input for additional visibleWhenActionIds choices", async () => {
    interaction = () => {
      const init = confirmInit("req-collab-confirm");
      const req = init.interaction?.request;
      if (req && "choices" in req) {
        req.choices.push({
          id: "deny_pair",
          label: "Always deny",
          description: "Block this pair",
          role: "destructive",
        });
        if (req.presentation.input) {
          req.presentation.input.visibleWhenActionIds = ["deny_pair"];
        }
      }
      return init;
    };

    const { core } = await openCard("req-collab-confirm", false);
    core.selectConfirmChoice(0);
    expect(core.showConfirmInput.value).toBe(false);
    core.selectConfirmChoice(1);
    expect(core.showConfirmInput.value).toBe(true);
    core.selectConfirmChoice(2);
    expect(core.showConfirmInput.value).toBe(true);
  });
});
