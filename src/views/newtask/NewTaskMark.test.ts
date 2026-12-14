import { flushPromises, mount, type VueWrapper } from "@vue/test-utils";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { nextTick } from "vue";
import NewTaskMark from "./NewTaskMark.vue";
import { i18n } from "../../i18n";
import { resetSessionMarksForTest, sessionMarks } from "../../lib/sessionMarkStore";
import { draftOf, type MarkDraft, type StoredSessionMark } from "../../lib/sessionMarks";

const api = vi.hoisted(() => ({ load: vi.fn() }));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn(async () => vi.fn()) }));
vi.mock("../../lib/ipc", () => ({ sessionMarksLoad: api.load, sessionEditMark: vi.fn() }));

const stored = (glyph: string, color: StoredSessionMark["color"], label = "", updatedAtMs = 1): StoredSessionMark => ({ glyph, color, label, updatedAtMs });

let wrapper: VueWrapper | undefined;
let latest: MarkDraft;

async function mountRow(draft: MarkDraft = draftOf(null, "red"), props: Record<string, unknown> = {}) {
  latest = draft;
  wrapper = mount(NewTaskMark, {
    props: {
      modelValue: draft,
      "onUpdate:modelValue": async (next: MarkDraft) => {
        latest = next;
        await wrapper!.setProps({ modelValue: next });
      },
      ...props,
    },
    global: { plugins: [i18n] },
  });
  // The store reads the marks from a timer that was set at mount: let it run, then what it read.
  await new Promise((resolve) => setTimeout(resolve, 5));
  await flushPromises();
  return wrapper;
}
async function open() {
  await wrapper!.get(".nt-mark-toggle").trigger("click");
}
async function type(input: ReturnType<VueWrapper["get"]>, value: string) {
  (input.element as HTMLInputElement).value = value;
  await input.trigger("input");
}

beforeEach(() => {
  i18n.global.locale.value = "en";
  resetSessionMarksForTest();
  api.load.mockReset().mockResolvedValue({});
});
afterEach(() => {
  wrapper?.unmount();
  wrapper = undefined;
  resetSessionMarksForTest();
});

describe("the mark row of the new-task form", () => {
  it("is one quiet line until it is opened", async () => {
    await mountRow();
    expect(wrapper!.get(".nt-label").text()).toBe("Mark (optional)");
    expect(wrapper!.get(".nt-mark-toggle").text()).toContain("Add a mark…");
    expect(wrapper!.find(".nt-mark-clear").exists()).toBe(false);
    expect(wrapper!.find(".smf").exists()).toBe(false);
    await open();
    expect(wrapper!.find(".smf").exists()).toBe(true);
    expect(wrapper!.get(".nt-mark-toggle").attributes("aria-expanded")).toBe("true");
  });

  it("speaks Chinese when the app does", async () => {
    i18n.global.locale.value = "zh";
    await mountRow();
    expect(wrapper!.get(".nt-label").text()).toBe("标记（可选）");
    expect(wrapper!.get(".nt-mark-toggle").text()).toContain("添加标记");
  });

  it("makes a mark from a symbol, takes the first colour no session wears, and shows it in the summary", async () => {
    api.load.mockResolvedValue({ "claude:s1": stored("A", "red"), "claude:s2": stored("B", "orange") });
    await mountRow();
    await open();
    await type(wrapper!.get(".smf-gly input"), "f");
    expect(latest).toMatchObject({ glyph: "F", color: "gold", colorTouched: false, label: "" });
    expect(wrapper!.get(".nt-mark-chip").text()).toContain("F");
    // The summary names the colour when there is no label.
    expect(wrapper!.get(".nt-mark-text").text()).toBe("Gold");
    expect(wrapper!.find(".nt-mark-clear").exists()).toBe(true);
  });

  it("keeps a colour that was picked, and a label that was typed", async () => {
    await mountRow();
    await open();
    await type(wrapper!.get(".smf-lbl input"), "前端");
    await wrapper!.get('.smf-color[aria-label="Blue"]').trigger("click");
    expect(latest).toMatchObject({ glyph: "", label: "前端", color: "blue", colorTouched: true });
    // A label alone is a mark: the dot with the label beside it.
    expect(wrapper!.get(".nt-mark-text").text()).toBe("前端");
  });

  it("offers the marks in use for one click", async () => {
    api.load.mockResolvedValue({ "claude:s1": stored("F", "teal", "前端") });
    await mountRow();
    await open();
    const common = wrapper!.findAll(".smf-common button");
    expect(common).toHaveLength(1);
    await common[0].trigger("click");
    expect(latest).toMatchObject({ glyph: "F", color: "teal", label: "前端", colorTouched: true });
  });

  it("clears what was made", async () => {
    await mountRow(draftOf({ glyph: "F", color: "blue", label: "iOS发版" }, "red"));
    expect(wrapper!.get(".nt-mark-text").text()).toBe("iOS发版");
    await wrapper!.get(".nt-mark-clear").trigger("click");
    expect(latest).toMatchObject({ glyph: "", label: "", colorTouched: false });
    expect(wrapper!.get(".nt-mark-toggle").text()).toContain("Add a mark…");
    expect(wrapper!.find(".nt-mark-clear").exists()).toBe(false);
  });

  it("refuses a colour emoji and says why, without keeping it", async () => {
    await mountRow();
    await open();
    await type(wrapper!.get(".smf-gly input"), "🚀");
    expect(wrapper!.get('[role="alert"]').text()).toContain("not");
    expect(latest.glyph).toBe("");
    await type(wrapper!.get(".smf-gly input"), "F");
    expect(wrapper!.find('[role="alert"]').exists()).toBe(false);
  });

  it("shows the reason the host gives", async () => {
    await mountRow(draftOf(null, "red"), { error: "The label must be at most 8 characters." });
    expect(wrapper!.get('[role="alert"]').text()).toBe("The label must be at most 8 characters.");
  });

  it("follows the store for the colour nobody picked", async () => {
    await mountRow();
    await open();
    await type(wrapper!.get(".smf-gly input"), "F");
    expect(latest.color).toBe("red");
    const taken = { "claude:s1": stored("A", "red") };
    sessionMarks.value = taken;
    api.load.mockResolvedValue(taken);
    await nextTick();
    await type(wrapper!.get(".smf-lbl input"), "x");
    expect(latest.color).toBe("orange");
  });
});
