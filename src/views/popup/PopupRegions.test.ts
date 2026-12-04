import { defineComponent, h, ref, shallowRef } from "vue";
import { enableAutoUnmount, flushPromises, mount } from "@vue/test-utils";
import { createI18n } from "vue-i18n";
import { afterEach, expect, it, vi } from "vitest";
import en from "../../i18n/en";
import type { PopupInit } from "../../lib/types";
import { createPopupContexts, type PopupMemberEntry } from "./context";
import type { PopupScope } from "./usePopupCore";
import PopupRegions from "./PopupRegions.vue";

const mocks = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: mocks.invoke, convertFileSrc: (path: string) => path }));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn(async () => () => {}) }));
vi.mock("@tauri-apps/api/window", () => ({ getCurrentWindow: () => ({ setAlwaysOnTop: vi.fn() }) }));
vi.mock("@tauri-apps/api/webview", () => ({ getCurrentWebview: () => ({ onDragDropEvent: async () => () => {} }) }));
vi.mock("@crabnebula/tauri-plugin-drag", () => ({ startDrag: vi.fn() }));

function init(id: string): PopupInit {
  return {
    theme: "light", alwaysOnTop: false, sourceName: "Codex", project: "/project", projectName: `Workspace ${id}`,
    language: "en", warm: true,
    interaction: { type: "ask", request: { id, isMarkdown: true, selectOnly: false, single: false, outputFormat: "text",
      message: { text: "", files: [] }, questions: [{ message: id, predefinedOptions: [] }] } },
  };
}

function createMember(id: string): PopupMemberEntry {
  const scope: PopupScope = {
    requestId: id, active: ref(id === "A"), blocked: ref(false), ready: vi.fn(), close: vi.fn(), draft: vi.fn(),
    markLater: vi.fn(),
    preview: async () => ({ revision: 1, side: "closed", mainWidth: 560, mainHeight: 620 }),
  };
  return { id, contexts: createPopupContexts(scope), scope };
}

enableAutoUnmount(afterEach);
afterEach(() => vi.unstubAllGlobals());

it("keeps surviving cards and their focused editor in place as members and the representative change", async () => {
  vi.stubGlobal("requestAnimationFrame", (callback: FrameRequestCallback) => { queueMicrotask(() => callback(0)); return 1; });
  vi.stubGlobal("cancelAnimationFrame", vi.fn());
  let finishD!: () => void;
  const pendingD = new Promise<void>(resolve => { finishD = resolve; });
  mocks.invoke.mockImplementation(async (command: string, args: { requestId: string }) => {
    if (command === "popup_init") {
      if (args.requestId === "D") await pendingD;
      return init(args.requestId);
    }
    if (command === "popup_agent_resolved") return {};
    if (command === "todos_list") return [];
    if (command === "popup_update_state") return { available: false, pending: false };
    return false;
  });

  const members = shallowRef<PopupMemberEntry[]>([]);
  const representativeId = ref("A");
  let a!: PopupMemberEntry, b!: PopupMemberEntry, c!: PopupMemberEntry, d!: PopupMemberEntry;
  const Host = defineComponent({
    setup() {
      [a, b, c, d] = ["A", "B", "C", "D"].map(createMember);
      members.value = [a, b];
      return () => h(PopupRegions, { members: members.value, representativeId: representativeId.value });
    },
  });
  const wrapper = mount(Host, {
    attachTo: document.body,
    global: { plugins: [createI18n({ legacy: false, locale: "en", messages: { en } })], stubs: { transition: false } },
  });
  expect(wrapper.find(".popup.popup-status").exists()).toBe(true);
  await flushPromises();

  const content = wrapper.get(".content").element;
  const cards = () => wrapper.findAll(".content > .question-pane");
  const [cardA] = cards();
  const textarea = cardA.get<HTMLTextAreaElement>("textarea").element;
  const parent = textarea.parentNode;
  textarea.focus();
  textarea.dispatchEvent(new CompositionEvent("compositionstart", { bubbles: true }));
  textarea.value = "unfinished answer";
  textarea.dispatchEvent(new InputEvent("input", { bubbles: true, isComposing: true }));
  textarea.setSelectionRange(2, 7, "backward");

  function expectCards(...ids: string[]) {
    const rendered = cards();
    expect(rendered.map(card => card.get('[data-find-seg="q-0-msg"]').text())).toEqual(ids);
    const surviving = rendered[ids.indexOf("A")];
    expect(wrapper.get(".content").element).toBe(content);
    expect(surviving.element).toBe(cardA.element);
    expect(surviving.get("textarea").element).toBe(textarea);
    expect(textarea.parentNode).toBe(parent);
    expect(document.activeElement).toBe(textarea);
    expect([textarea.selectionStart, textarea.selectionEnd, textarea.selectionDirection]).toEqual([2, 7, "backward"]);
    expect(textarea.value).toBe("unfinished answer");
    expect(a.contexts.ctx.inputByQ.value[0]).toBe("");
  }
  expectCards("A", "B");
  members.value = [c, a, b];
  await flushPromises();
  expectCards("C", "A", "B");
  members.value = [a, b];
  await flushPromises();
  expectCards("A", "B");
  members.value = [a, b, d];
  await flushPromises();
  expectCards("A", "B");
  finishD();
  await flushPromises();
  expectCards("A", "B", "D");

  const memberNodes = () => wrapper.findAll(".question-pane, input[type=file], .an-layer").map(node => node.element);
  const footer = () => wrapper.get(".footer");
  const primaryButton = () => wrapper.get(".footer > .btn-primary").element;
  const representativeNodes = () => {
    const footerControls = Array.from(footer().element.children).filter(node => node !== primaryButton());
    expect(footerControls).toContain(footer().get("button:first-child").element);
    expect(footerControls).toContain(footer().get(".btn-later").element);
    return [wrapper.get(".navbar").element, wrapper.get(".composer-dock").element, ...footerControls];
  };
  const beforeMembers = memberNodes();
  const beforeRepresentative = representativeNodes();
  const beforeFooter = footer().element;
  const beforePrimary = primaryButton();
  representativeId.value = "B";
  await flushPromises();
  expectCards("A", "B", "D");
  memberNodes().forEach((node, index) => expect(node).toBe(beforeMembers[index]));
  // The visit keeps its footer and primary button. The navbar, composer dock and all member-owned footer controls are replaced.
  expect(footer().element).toBe(beforeFooter);
  expect(primaryButton()).toBe(beforePrimary);
  const afterRepresentative = representativeNodes();
  expect(afterRepresentative).toHaveLength(beforeRepresentative.length);
  afterRepresentative.forEach((node, index) => expect(node).not.toBe(beforeRepresentative[index]));
  beforeRepresentative.forEach(node => expect(node.isConnected).toBe(false));
  expect(wrapper.get(".navbar").text()).toContain("Workspace B");
});
