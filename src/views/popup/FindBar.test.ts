import { computed, defineComponent, h, nextTick, ref } from "vue";
import { enableAutoUnmount, mount } from "@vue/test-utils";
import { afterEach, describe, expect, it, vi } from "vitest";
import { i18n } from "../../i18n";
import FindBar from "./FindBar.vue";
import type { FindScope } from "./attachmentFind";
enableAutoUnmount(afterEach);

describe("find bar moving between sibling panes", () => {
  it("keeps the shared input ref and focus when the new main bar mounts before the old attachment bar unmounts", async () => {
    const scope = ref<FindScope>("attachment"), input = ref<HTMLInputElement | null>(null);
    const find = {
      findScope: scope, findStatus: computed(() => "ready" as const),
      openFind: (_prefill = false, target: FindScope = scope.value) => { scope.value = target; },
      findTotal: computed(() => 2), findQuery: ref("alpha"), findCaseSensitive: ref(false), findCountLabel: computed(() => "1/2"),
      findNoMatch: computed(() => false), findInputEl: input, closeFind: vi.fn(), goFind: vi.fn(), onFindQueryInput: vi.fn(), toggleFindCase: vi.fn(),
    };
    const wrapper = mount(defineComponent({ setup() {
      return () => h("div", [h("main", scope.value === "question" ? [h(FindBar, { find, previewOpen: true })] : []),
        h("aside", scope.value === "attachment" ? [h(FindBar, { find, previewOpen: true })] : [])]);
    } }), { attachTo: document.body, global: { plugins: [i18n] } });
    await nextTick(); scope.value = "question"; await nextTick(); await nextTick();
    expect(wrapper.findAll(".popup-find-bar")).toHaveLength(1);
    expect(input.value).toBe(wrapper.get("main input").element);
    expect(document.activeElement).toBe(input.value);
    scope.value = "attachment"; await nextTick(); await nextTick();
    expect(input.value).toBe(wrapper.get("aside input").element);
    expect(document.activeElement).toBe(input.value);
  });
});

describe("find bar naming what it searches", () => {
  const find = () => ({
    findScope: ref<FindScope>("question"), findStatus: computed(() => "ready" as const),
    openFind: vi.fn(), findTotal: computed(() => 0), findQuery: ref(""), findCaseSensitive: ref(false),
    findCountLabel: computed(() => ""), findNoMatch: computed(() => false), findInputEl: ref<HTMLInputElement | null>(null),
    closeFind: vi.fn(), goFind: vi.fn(), onFindQueryInput: vi.fn(), toggleFindCase: vi.fn(),
  });
  const bar = (props: { label?: string; questionLabel?: string }) =>
    mount(FindBar, { props: { find: find(), previewOpen: true, ...props }, global: { plugins: [i18n] } });

  it("speaks of the popup unless the page names its own text", () => {
    i18n.global.locale.value = "en";
    const popup = bar({});
    expect(popup.get(".popup-find-bar").attributes("aria-label")).toBe("Find in popup");
    expect(popup.get("option[value='question']").text()).toBe("Question");
    const record = bar({ label: "Find in this record", questionLabel: "This record" });
    expect(record.get(".popup-find-bar").attributes("aria-label")).toBe("Find in this record");
    expect(record.get("option[value='question']").text()).toBe("This record");
    // The attachment scope is the same wherever the bar is.
    expect(record.get("option[value='attachment']").text()).toBe(popup.get("option[value='attachment']").text());
  });
});
