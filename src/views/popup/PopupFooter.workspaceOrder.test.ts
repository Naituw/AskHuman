import { mount } from "@vue/test-utils";
import { createI18n } from "vue-i18n";
import { computed, h, provide, ref } from "vue";
import { beforeAll, describe, expect, it, vi } from "vitest";
import en from "../../i18n/en";
import { createCascade } from "./cssCascade.testkit";
import { workspaceKey } from "./inboxWorkspace";
import PopupFooter from "./PopupFooter.vue";
import type { PopupContext, PopupMemberEntry } from "./context";

// In the persistent workspace footer, quick-reply and annotation anchors sit on the left beside Cancel,
// while every action button after `.spacer` stays anchored on the right—even on cards without Quick Reply
// (such as Agent failure / stop cards, confirmations, notes, and the loading placeholder).
let cascade!: ReturnType<typeof createCascade>;
beforeAll(async () => {
  // Vitest hands CSS imports an empty string, so read the stylesheet from disk.
  const { readFileSync } = await vi.importActual<{ readFileSync(path: string, encoding: "utf8"): string }>("node:fs");
  cascade = createCascade(readFileSync("src/views/popup/workspace.css", "utf8"));
});

const fixed = <T>(value: T) => computed(() => value);

interface FooterScenario {
  kind: "single" | "multi" | "confirm" | "note" | "waiting";
  quickReply?: boolean;
  annotations?: number;
  noteAction?: "received" | "interject" | "unavailable";
  allViewed?: boolean;
  unanswered?: number;
}

function mountWorkspaceFooter(scenario: FooterScenario) {
  let member: PopupMemberEntry | undefined;
  if (scenario.kind !== "waiting") {
    const isNote = scenario.kind === "note";
    const isConfirm = scenario.kind === "confirm";
    const isMulti = scenario.kind === "multi";
    const unanswered = scenario.unanswered ?? 0;
    const notes = Array.from({ length: scenario.annotations ?? 0 }, (_, index) => ({
      id: index + 1,
      quote: "q",
      note: "n",
      start: index,
      end: index + 1,
      anchored: true,
    }));
    const ctx: Partial<PopupContext> = {
      isNote: fixed(isNote),
      isConfirm: fixed(isConfirm),
      isMulti: fixed(isMulti),
      noteAction: fixed(scenario.noteAction ?? "received"),
      submitting: ref(false),
      picturesPending: fixed(false),
      popupActive: fixed(true),
      showWakeConfirm: ref(false),
      dismissWakeConfirm: vi.fn(),
      confirmWake: vi.fn(),
      clearUnavailableReply: vi.fn(),
      request: ref(null),
      setupHint: ref(null),
      armedDirective: ref(null),
      mixedSend: fixed(false),
      mixedPageSending: fixed(false),
      canSendMixedPage: fixed(false),
      actionQuestionIndex: fixed(0),
      total: fixed(isMulti ? 2 : 1),
      verticalMode: fixed(false),
      lastSeen: fixed(false),
      allViewed: fixed(scenario.allViewed ?? false),
      questions: fixed(
        (isMulti ? ["First", "Second"] : ["Only"]).map(message => ({ message, predefinedOptions: [] })),
      ),
      isAnswered: (index: number) => index >= unanswered,
      nextPrimary: fixed(true),
      submitPrimary: fixed(false),
      onLastQuestion: fixed(!isMulti),
      submitShowsCmdEnter: fixed(false),
      canGoPrev: fixed(false),
      canSubmit: fixed(true),
      submitKeyLabel: fixed("⌘↵"),
      confirmRequest: ref(null),
      confirmCanSubmit: fixed(true),
      cancelKeyHint: false,
      requestCancel: vi.fn(),
      goPrev: vi.fn(),
      goNext: vi.fn(),
      submit: vi.fn(),
      submitConfirm: vi.fn(),
      requestConfirmClose: vi.fn(),
      laterAvailable: fixed(false),
      laterMarked: fixed(false),
      toggleLater: vi.fn(),
      quickReplyAvailable: fixed(scenario.quickReply ?? false),
      quickReplyOpen: ref(false),
      quickReplyIndex: ref(0),
      quickReplyItems: fixed([]),
      quickReplyPresetTargets: fixed(0),
      toggleQuickReply: vi.fn(),
      chooseQuickReplyItem: vi.fn(),
      closeQuickReply: vi.fn(),
      annotationNotes: ref(notes),
      annotationListOpen: ref(false),
      annotationListIndex: ref(0),
      toggleAnnotationList: vi.fn(),
      closeAnnotationList: vi.fn(),
      locateAnnotation: vi.fn(),
      editAnnotation: vi.fn(),
      removeAnnotation: vi.fn(),
      noteReplyDisabled: fixed(false),
    };
    member = {
      id: "request",
      contexts: {
        ctx: ctx as PopupContext,
        attachmentPanel: {} as PopupMemberEntry["contexts"]["attachmentPanel"],
      },
    };
  }

  return mount(
    {
      setup() {
        provide(workspaceKey, ref(true));
        return () => h("div", { class: "inbox-workspace" }, [
          h("div", { class: "popup-main" }, [h(PopupFooter, { member })]),
        ]);
      },
    },
    {
      global: {
        plugins: [createI18n({ legacy: false, locale: "en", messages: { en } })],
      },
    },
  );
}

function classify(el: Element): string {
  if (el.classList.contains("spacer")) return "spacer";
  if (el.classList.contains("an-anchor")) return "annotations";
  if (el.classList.contains("qr-anchor")) return "quick-reply";
  if (el.classList.contains("nav-unanswered")) return "unanswered";
  if (el.classList.contains("nav-previous")) return "prev";
  if (el.classList.contains("nav-primary")) return "primary";
  if (el.classList.contains("nav-submit")) return "submit";
  if (el.classList.contains("nav-progress")) return "progress";
  if (el.textContent?.includes(en.common.cancel)) return "cancel";
  if (el.textContent?.includes(en.popup.note.clear)) return "clear";
  return el.className || el.tagName.toLowerCase();
}

function visualLayout(scenario: FooterScenario) {
  const wrapper = mountWorkspaceFooter(scenario);
  const items = Array.from(wrapper.get(".footer").element.children).map((el, index) => ({
    role: classify(el),
    order: Number(cascade(el, "order") ?? 0),
    index,
  }));
  const ordered = [...items].sort((a, b) => a.order - b.order || a.index - b.index);
  return {
    roles: ordered.map(item => item.role),
    orders: Object.fromEntries(items.map(item => [item.role, item.order])),
  };
}

describe("persistent workspace footer visual order", () => {
  it("keeps Send on the right for single-question cards without Quick Reply (failure / stop cards)", () => {
    const layout = visualLayout({ kind: "single", quickReply: false });
    expect(layout.roles).toEqual(["cancel", "spacer", "primary"]);
    expect(layout.orders).toEqual({ cancel: 0, spacer: 1, primary: 2 });
  });

  it("keeps Submit on the right for confirmation cards", () => {
    const layout = visualLayout({ kind: "confirm" });
    expect(layout.roles).toEqual(["cancel", "spacer", "primary"]);
    expect(layout.orders).toEqual({ cancel: 0, spacer: 1, primary: 2 });
  });

  it("places Quick Reply and Annotations beside Cancel on the left while keeping Send on the right", () => {
    const layout = visualLayout({ kind: "single", quickReply: true, annotations: 2 });
    expect(layout.roles).toEqual(["cancel", "quick-reply", "annotations", "spacer", "primary"]);
    expect(layout.orders).toEqual({ cancel: 0, "quick-reply": 0, annotations: 0, spacer: 1, primary: 2 });
  });

  it("keeps the unanswered hint right before navigation controls on multi-question cards without Quick Reply", () => {
    const layout = visualLayout({ kind: "multi", quickReply: false, allViewed: true, unanswered: 1 });
    expect(layout.roles).toEqual(["cancel", "spacer", "unanswered", "prev", "primary", "submit"]);
    expect(layout.orders).toEqual({ cancel: 0, spacer: 1, unanswered: 1, prev: 2, primary: 2, submit: 2 });
  });

  it("keeps progress and navigation controls on the right before all questions are viewed", () => {
    const layout = visualLayout({ kind: "multi", quickReply: true, allViewed: false });
    expect(layout.roles).toEqual(["cancel", "quick-reply", "spacer", "prev", "primary", "progress"]);
    expect(layout.orders).toEqual({ cancel: 0, "quick-reply": 0, spacer: 1, prev: 2, primary: 2, progress: 2 });
  });

  it("keeps note annotations on the left and Clear + Received on the right", () => {
    const layout = visualLayout({ kind: "note", noteAction: "unavailable", annotations: 1 });
    expect(layout.roles).toEqual(["annotations", "spacer", "clear", "primary"]);
    expect(layout.orders).toEqual({ annotations: 0, spacer: 1, clear: 2, primary: 2 });
  });

  it("keeps the loading placeholder Send button anchored on the right", () => {
    const layout = visualLayout({ kind: "waiting" });
    expect(layout.roles).toEqual(["spacer", "primary"]);
    expect(layout.orders).toEqual({ spacer: 1, primary: 2 });
  });
});
