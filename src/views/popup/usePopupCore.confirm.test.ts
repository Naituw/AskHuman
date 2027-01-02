import { computed, defineComponent, h, ref } from "vue";
import { mount, flushPromises, type VueWrapper } from "@vue/test-utils";
import { createI18n } from "vue-i18n";
import { afterEach, describe, expect, it, vi } from "vitest";
import en from "../../i18n/en";
import type { ConfirmChoice, PopupInit } from "../../lib/types";
const mocks = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: mocks.invoke }));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn(async () => () => {}) }));
vi.mock("@tauri-apps/api/window", () => ({ getCurrentWindow: () => ({ setAlwaysOnTop: vi.fn() }) }));
vi.mock("@tauri-apps/api/webview", () => ({ getCurrentWebview: () => ({ onDragDropEvent: async () => () => {} }) }));
vi.mock("@crabnebula/tauri-plugin-drag", () => ({ startDrag: vi.fn() }));
import { usePopupCore, type PopupScope } from "./usePopupCore";

import { desktopPlatform } from "../../lib/platform";
import type { usePopupFind } from "./usePopupFind";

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
  const i18n = createI18n({ legacy: false, locale: "en", messages: { en } });
  let ctx!: ReturnType<typeof usePopupCore>;
  wrapper = mount(defineComponent({
    setup() { ctx = usePopupCore(scope); return () => h("div"); },
  }), { global: { plugins: [i18n] } });
  await flushPromises();
  return ctx;
}

function variant(group: string, level: number): ConfirmChoice {
  const label = group + level;
  return {
    id: label, label, role: "primary", description: "  Scope " + level + "  ",
    variant: { group, level, levelLabel: "Level " + level, segmentLabel: String(level), recommended: level === 2 },
  };
}

function shortcut(row: number) {
  const modifier = desktopPlatform === "mac" ? { metaKey: true } : { ctrlKey: true };
  window.dispatchEvent(new KeyboardEvent("keydown", { key: String(row), ...modifier }));
}

describe("confirm display rows", () => {
  it("maps shortcuts and Find segments through the active variants and freezes choices during submission", async () => {
    const ctx = await mountCore({
      theme: "light", alwaysOnTop: false, sourceName: "Codex", project: "/work/SampleApp", projectName: "SampleApp",
      language: "en", warm: true,
      interaction: { type: "confirm", request: {
        id: "a", title: "Continue?", context: [], detail: { summary: "Review", bodyMd: "" },
        choices: [
          { id: "once", label: "Once", description: "", role: "primary" },
          variant("A", 3), variant("B", 1),
          { id: "deny", label: "Deny", description: " ", role: "destructive" },
          variant("A", 1), variant("B", 2), variant("A", 2), variant("B", 3),
        ],
        presentation: { type: "singleSelectSubmit", submitLabel: "Submit" },
        dismissActionId: "deny", createdAtMs: 1, expiresAtMs: 2,
      } },
    });
    const find = ctx.find.value as ReturnType<typeof usePopupFind>;
    const texts = () => find.segmentsFor("").filter(s => s.id.startsWith("confirm-choice-")).map(s => s.text);
    expect(ctx.confirmVariantLevels.value).toEqual([
      { level: 1, label: "1", prefixLabel: "Level 1", recommended: false },
      { level: 2, label: "2", prefixLabel: "Level 2", recommended: true },
      { level: 3, label: "3", prefixLabel: "Level 3", recommended: false },
    ]);
    expect(ctx.confirmVariantRecommendedLevel.value).toBe(2);
    expect(ctx.confirmVariantLevel.value).toBe(2);
    expect(texts()).toEqual(["Once", "A2\nScope 2", "B2\nScope 2", "Deny"]);
    for (const [row, index] of [0, 6, 5, 3].entries()) {
      shortcut(row + 1);
      expect(ctx.confirmChoiceIndex.value).toBe(index);
    }
    ctx.selectConfirmVariantLevel(1);
    expect(ctx.confirmChoiceIndex.value).toBe(3);
    shortcut(3);
    expect(ctx.confirmChoiceIndex.value).toBe(2);
    ctx.selectConfirmVariantLevel(3);
    expect(ctx.confirmChoiceIndex.value).toBe(7);
    expect(texts()).toEqual(["Once", "A3\nScope 3", "B3\nScope 3", "Deny"]);
    ctx.submitting.value = true;
    ctx.selectConfirmChoice(0);
    shortcut(2);
    ctx.selectConfirmVariantLevel(1);
    expect(ctx.confirmChoiceIndex.value).toBe(7);
    expect(ctx.confirmVariantLevel.value).toBe(3);
  });
});
