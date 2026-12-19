import { flushPromises, mount } from "@vue/test-utils";
import { createI18n } from "vue-i18n";
import { computed, h, nextTick, ref, shallowRef } from "vue";
import { describe, expect, it, vi } from "vitest";
import en from "../../i18n/en";
import { useRequestPageInbox } from "./requestPageInbox.testkit";
import { askToSend, noteToSend } from "./requestPageSend.testkit";
import PopupFooter from "./PopupFooter.vue";
import type { PopupContext, PopupMemberEntry } from "./context";

const fixed = <T>(value: T) => computed(() => value);

function request(id: string, isNote = false) {
  const submit = vi.fn(), goNext = vi.fn(), setupHintAct = vi.fn(), setupHintDismiss = vi.fn();
  const noteAction = ref<"received" | "interject">("received");
  const ctx: Partial<PopupContext> = {
    isNote: fixed(isNote), isConfirm: fixed(false), isMulti: fixed(!isNote),
    noteAction: computed(() => noteAction.value), submitting: ref(false), picturesPending: fixed(false),
    popupActive: fixed(true), showWakeConfirm: ref(false), dismissWakeConfirm: vi.fn(), confirmWake: vi.fn(),
    request: ref(null), setupHint: ref({ id: "remote", page: "remote" }), setupHintAct, setupHintDismiss,
    armedDirective: ref(null), mixedSend: fixed(false), mixedPageSending: fixed(false), canSendMixedPage: fixed(false),
    actionQuestionIndex: fixed(0), total: fixed(2), verticalMode: fixed(false), lastSeen: fixed(false), allViewed: fixed(true),
    questions: fixed(["First", "Second"].map(message => ({ message, predefinedOptions: [] }))), isAnswered: () => false,
    nextPrimary: fixed(true), submitPrimary: fixed(false), onLastQuestion: fixed(false), submitShowsCmdEnter: fixed(false),
    canGoPrev: fixed(false), canSubmit: fixed(true), submitKeyLabel: fixed(""), submit, goNext,
    laterAvailable: fixed(false), laterMarked: fixed(false), toggleLater: vi.fn(),
  };
  const member: PopupMemberEntry = {
    id, contexts: { ctx: ctx as PopupContext, attachmentPanel: {} as PopupMemberEntry["contexts"]["attachmentPanel"] },
  };
  return { member, noteAction, submit, goNext, setupHintAct, setupHintDismiss };
}

function footer(member: PopupMemberEntry) {
  const current = shallowRef(member);
  const wrapper = mount({ render: () => h("div", [h(PopupFooter, { member: current.value })]) }, {
    global: {
      plugins: [createI18n({ legacy: false, locale: "en", messages: { en } })],
      stubs: { AnnotationChip: true, QuickReplyMenu: true, NoteWakeConfirm: true },
    },
  });
  async function show(member: PopupMemberEntry) {
    current.value = member;
    await nextTick();
  }
  return { wrapper, show, primary: () => wrapper.get(".footer > button.note-send, .footer > button.btn-primary") };
}

function mouse(button: Element, type: "mousedown" | "mouseup" | "click", detail = 1) {
  const event = new MouseEvent(type, { bubbles: true, cancelable: true, detail });
  button.dispatchEvent(event);
  return event;
}

describe("press and release on a retained footer control", () => {
  it.each([true, false])("discards a pointer click across a role change (started on a note: %s)", async startsOnNote => {
    const note = request("n", true), question = request("q");
    const { show, primary } = footer((startsOnNote ? note : question).member);
    const button = primary();
    const label = Array.from(button.element.childNodes).find(node => node.nodeType === Node.TEXT_NODE && node.textContent?.trim());
    mouse(button.element, "mousedown");
    await show((startsOnNote ? question : note).member);
    expect(primary().element).toBe(button.element);
    expect(label?.parentElement).toBe(button.element);
    expect(primary().text()).toContain(startsOnNote ? "Next" : "Received");
    mouse(button.element, "mouseup");
    mouse(button.element, "click");
    expect(note.submit).not.toHaveBeenCalled();
    expect(question.goNext).not.toHaveBeenCalled();
  });

  it("runs one ordinary press and release and keeps navigation's focus behavior", () => {
    const question = request("q");
    const { primary } = footer(question.member);
    const button = primary();
    const press = mouse(button.element, "mousedown");
    expect(press.defaultPrevented).toBe(true);
    mouse(button.element, "mouseup");
    mouse(button.element, "click");
    expect(question.goNext).toHaveBeenCalledTimes(1);
  });

  it("runs a detail-zero click on the new role even after a press on the old one", async () => {
    const question = request("q"), note = request("n", true);
    const { show, primary } = footer(question.member);
    mouse(primary().element, "mousedown");
    await show(note.member);
    mouse(primary().element, "click", 0);
    expect(question.goNext).not.toHaveBeenCalled();
    expect(note.submit).toHaveBeenCalledTimes(1);
  });

  it("requires a press for a pointer click on a newly mounted button", () => {
    const note = request("n", true);
    const { primary } = footer(note.member);
    mouse(primary().element, "click");
    expect(note.submit).not.toHaveBeenCalled();
    (primary().element as HTMLButtonElement).click();
    expect(note.submit).toHaveBeenCalledTimes(1);
  });

  it("discards the click when the note action changes with the same submit callback", async () => {
    const note = request("n", true);
    const { primary } = footer(note.member);
    mouse(primary().element, "mousedown");
    note.noteAction.value = "interject";
    await nextTick();
    mouse(primary().element, "mouseup");
    expect(primary().text()).toContain("Interject");
    mouse(primary().element, "click");
    expect(note.submit).not.toHaveBeenCalled();
  });

  it.each([
    [".footer > button:last-of-type", "submit"],
    ['[data-testid="setup-hint-action"]', "setupHintAct"],
    ['[data-testid="setup-hint-dismiss"]', "setupHintDismiss"],
  ] as const)("guards a retained %s when two ready questions exchange ownership", async (selector, invoke) => {
    const old = request("q1"), next = request("q2");
    const { show, wrapper } = footer(old.member);
    const button = wrapper.get(selector);
    mouse(button.element, "mousedown");
    await show(next.member);
    expect(wrapper.get(selector).element).toBe(button.element);
    mouse(button.element, "mouseup");
    mouse(button.element, "click");
    expect(old[invoke]).not.toHaveBeenCalled();
    expect(next[invoke]).not.toHaveBeenCalled();
    mouse(button.element, "mousedown");
    mouse(button.element, "mouseup");
    mouse(button.element, "click");
    expect(next[invoke]).toHaveBeenCalledTimes(1);
  });
});

describe("a sequence-earlier note joins a pressed question footer", () => {
  const rig = useRequestPageInbox(true);
  it.each(["Send", "Cancel", "Submit"])("requires a new press on %s after promotion", async label => {
    const q = askToSend("q", 2);
    if (label === "Submit" && q.interaction.type === "ask") {
      q.interaction.request.questions.push({ message: "Second question", predefinedOptions: [] });
    }
    await rig.mountInbox(q);
    if (label === "Submit") await rig.pane("q").get('.q-card[data-q-index="1"]').trigger("mousedown");
    await rig.pane("q").findAll("textarea")[0].setValue("ready to send");
    const control = () => rig.pane("q").findAll<HTMLButtonElement>(".footer button").find(button => button.text().startsWith(label))!.element;
    const button = control();
    mouse(button, "mousedown");
    await rig.arrive(noteToSend("n", 1));
    expect(control()).toBe(button);
    expect(button.disabled).toBe(false);
    mouse(button, "mouseup");
    mouse(button, "click");
    await flushPromises();
    expect(rig.invoke.mock.calls.filter(([name]) => name === "submit_popup" || name === "cancel_popup")).toEqual([]);
    expect(rig.inbox.find(".page-cancel-dialog").exists()).toBe(false);
    const press = mouse(button, "mousedown");
    if (label === "Cancel") expect(press.defaultPrevented).toBe(true);
    mouse(button, "mouseup");
    mouse(button, "click");
    await flushPromises();
    if (label === "Cancel") expect(rig.inbox.find(".page-cancel-dialog").exists()).toBe(true);
    else expect(rig.invoke.mock.calls.filter(([name]) => name === "submit_popup").map(([, args]) => args.requestId)).toEqual(["n", "q"]);
  });
});
