import { mount } from "@vue/test-utils";
import { createI18n } from "vue-i18n";
import { computed, ref } from "vue";
import { describe, expect, it, vi } from "vitest";
import en from "../../i18n/en";
import PopupFooter from "./PopupFooter.vue";
import type { PopupContext, PopupMemberEntry } from "./context";

// The "Answer later" button of the shared popup page (docs/specs/popup-inbox-collapse.md C10, C21, C24): one button in
// the same place in all three footer layouts; its label follows the request's mark, and a standalone window has none.

type Layout = "single" | "multi" | "confirm";
function footer(layout: Layout, options: { available?: boolean; marked?: boolean; submitting?: boolean } = {}) {
  const toggleLater = vi.fn();
  const ctx: Partial<PopupContext> = {
    isNote: computed(() => false), isConfirm: computed(() => layout === "confirm"), isMulti: computed(() => layout === "multi"),
    verticalMode: computed(() => false), request: ref(null), setupHint: ref(null),
    submitting: ref(options.submitting ?? false), mixedSend: computed(() => false), mixedPageSending: computed(() => false),
    armedDirective: ref(null), actionQuestionIndex: computed(() => 0), total: computed(() => layout === "multi" ? 2 : 1),
    canGoPrev: computed(() => false), onLastQuestion: computed(() => layout !== "multi"),
    lastSeen: computed(() => false), allViewed: computed(() => false),
    submitShowsCmdEnter: computed(() => false), submitKeyLabel: computed(() => "⌘↵"),
    nextPrimary: computed(() => true), canSubmit: computed(() => true),
    confirmRequest: ref(null), confirmCanSubmit: computed(() => true), cancelKeyHint: false,
    requestCancel: vi.fn(), goPrev: vi.fn(), goNext: vi.fn(), submit: vi.fn(),
    submitConfirm: vi.fn(), requestConfirmClose: vi.fn(),
    laterAvailable: computed(() => options.available ?? true), laterMarked: computed(() => options.marked ?? false), toggleLater,
  };
  const member: PopupMemberEntry = {
    id: "request",
    contexts: { ctx: ctx as PopupContext, attachmentPanel: {} as PopupMemberEntry["contexts"]["attachmentPanel"] },
  };
  const wrapper = mount(PopupFooter, {
    props: { member, questionIsMulti: layout === "multi" },
    global: {
      plugins: [createI18n({ legacy: false, locale: "en", messages: { en } })],
      stubs: { AnnotationChip: true, QuickReplyMenu: true },
    },
  });
  return { wrapper, toggleLater };
}

describe("the footer's answer later button", () => {
  for (const layout of ["single", "multi", "confirm"] as const) {
    describe(`${layout} layout`, () => {
      it("sits right after Cancel and toggles the mark", async () => {
        const { wrapper, toggleLater } = footer(layout);
        const buttons = wrapper.findAll(".footer > .btn");
        const later = wrapper.get(".btn-later");
        expect(later.text()).toBe("Answer later");
        expect(buttons[0].text()).toContain("Cancel");
        expect(buttons[1].element).toBe(later.element);
        await later.trigger("click");
        expect(toggleLater).toHaveBeenCalledTimes(1);
      });

      it("offers to undo once the request is marked", () => {
        const { wrapper } = footer(layout, { marked: true });
        expect(wrapper.get(".btn-later").text()).toBe("Undo answer later");
        expect(wrapper.get(".btn-later").attributes("title")).toBe(en.popup.inbox.undoLaterHint);
      });

      it("is absent from a standalone window", () => {
        const { wrapper } = footer(layout, { available: false });
        expect(wrapper.find(".btn-later").exists()).toBe(false);
      });
    });
  }

  it("cannot be used while the answer is being sent", () => {
    const { wrapper } = footer("single", { submitting: true });
    expect(wrapper.get(".btn-later").attributes("disabled")).toBeDefined();
  });
});
