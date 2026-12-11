import { flushPromises, mount } from "@vue/test-utils";
import { onMounted } from "vue";
import { createI18n } from "vue-i18n";
import { expect, it, vi } from "vitest";
import en from "../../i18n/en";
import { fakePopupMember, fakePopupRegions } from "./PopupInboxView.testkit";
import { note, question } from "./pageProjection.testkit";

const { invoke } = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke }));
vi.mock("@tauri-apps/api/event", () => ({ listen: async () => () => {} }));
vi.mock("@tauri-apps/api/window", () => ({ getCurrentWindow: () => ({ setFocus: vi.fn() }) }));
vi.mock("@tauri-apps/api/webview", () => ({ getCurrentWebview: () => ({ onDragDropEvent: async () => () => {} }) }));
vi.mock("./PopupMember.vue", () => ({ default: fakePopupMember(scope => onMounted(() => scope.ready(scope.requestId))) }));
vi.mock("./PopupRegions.vue", () => ({ default: fakePopupRegions() }));
import PopupInboxView from "../PopupInboxView.vue";

it("projects a mixed inbox row", async () => {
  const requests = [question("separate", 0, { agentSessionId: "other" }), note("n1", 1), note("n2", 2), question("q", 3)];
  invoke.mockImplementation(async (command: string) => {
    if (command === "popup_inbox_init") return { recovered: false, requests, focusedRequestId: "separate" };
    if (command === "popup_inbox_layout") return { revision: 1, sidebarWidth: 240, mainWidth: 560, mainHeight: 620, previewWidth: 0 };
  });
  const wrapper = mount(PopupInboxView, {
    attachTo: document.body,
    global: { plugins: [createI18n({ legacy: false, locale: "en", messages: { en } })] },
  });
  try {
    await flushPromises();
    expect(wrapper.findAll(".inbox-row").map(row => row.attributes("data-inbox-row"))).toEqual(["separate", "q"]);
    // The row is the question's: what came with it is a count, not a tag that would read as a note's row.
    expect(wrapper.find('[data-inbox-row="q"] .inbox-kind').exists()).toBe(false);
    expect(wrapper.get('[data-inbox-row="q"] .inbox-row-count[data-kind="note"]').text()).toBe("2");
    expect(wrapper.get('[data-inbox-row="q"] .inbox-row-count[data-kind="note"]').attributes("title")).toBe("+2 notes");
    expect(wrapper.get("[data-form-id]").attributes("data-form-id")).toBe("separate");
  } finally {
    wrapper.unmount();
  }
});
