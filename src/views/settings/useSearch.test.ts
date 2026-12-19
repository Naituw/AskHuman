// The search field's behaviour: what a query lists, the keys that pick and open a hit, and the
// hotkey that brings the field up from anywhere in the window. What the index lists is in
// searchIndex.test.ts.
import { mount } from "@vue/test-utils";
import { computed, defineComponent, h, nextTick } from "vue";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { SearchEntry } from "./searchIndex";
import { MAX_SEARCH_RESULTS, useSettingsSearch } from "./useSearch";

vi.mock("../../lib/platform", () => ({ isMac: true }));

function entry(title: string, patch: Partial<SearchEntry> = {}): SearchEntry {
  return {
    route: { page: "popup", child: "" },
    element: title.toLowerCase().replace(/\s+/g, "-"),
    action: "",
    title,
    crumb: "Question window",
    extra: [],
    ...patch,
  };
}

const ENTRIES = [
  entry("Always on top", { extra: ["pin"] }),
  entry("Sound"),
  entry("Sound effects", { route: { page: "away", child: "" } }),
  entry("Quick replies"),
];

function mountSearch(entries: SearchEntry[] = ENTRIES) {
  const open = vi.fn(async (_target: SearchEntry, onReady: () => void) => { onReady(); });
  let search!: ReturnType<typeof useSettingsSearch>;
  const wrapper = mount(
    defineComponent({
      setup() {
        search = useSettingsSearch({ entries: computed(() => entries), open });
        return () => h("div");
      },
    }),
  );
  return { wrapper, search, open };
}

function key(key: string, init: KeyboardEventInit = {}) {
  return new KeyboardEvent("keydown", { key, cancelable: true, ...init });
}

afterEach(() => {
  document.body.innerHTML = "";
});

describe("useSettingsSearch: the results", () => {
  it("lists nothing for an empty or blank query", async () => {
    const { search } = mountSearch();
    expect(search.searchResults.value).toEqual([]);
    search.searchQuery.value = "   ";
    await nextTick();
    expect(search.searchResults.value).toEqual([]);
  });

  it("lists what matches the title or the extra wording, in the order of the index", async () => {
    const { search } = mountSearch();
    search.searchQuery.value = "sound";
    await nextTick();
    expect(search.searchResults.value.map((hit) => hit.title)).toEqual(["Sound", "Sound effects"]);
    search.searchQuery.value = "PIN";
    await nextTick();
    expect(search.searchResults.value.map((hit) => hit.title)).toEqual(["Always on top"]);
  });

  it("lists at most as many hits as are worth scrolling", async () => {
    const many = Array.from({ length: MAX_SEARCH_RESULTS + 8 }, (_unused, index) => entry(`Option ${index}`));
    const { search } = mountSearch(many);
    search.searchQuery.value = "option";
    await nextTick();
    expect(search.searchResults.value).toHaveLength(MAX_SEARCH_RESULTS);
  });

  it("starts from the first hit again whenever the query changes", async () => {
    const { search } = mountSearch();
    search.searchQuery.value = "sound";
    await nextTick();
    search.onSearchKeydown(key("ArrowDown"));
    expect(search.searchSelected.value).toBe(1);
    search.searchQuery.value = "sounds";
    await nextTick();
    expect(search.searchSelected.value).toBe(0);
  });
});

describe("useSettingsSearch: the keys of the field", () => {
  it("moves the pick with the arrows, round the ends, without moving the caret", async () => {
    const { search } = mountSearch();
    search.searchQuery.value = "sound";
    await nextTick();
    const down = key("ArrowDown");
    search.onSearchKeydown(down);
    expect(down.defaultPrevented).toBe(true);
    expect(search.searchSelected.value).toBe(1);
    search.onSearchKeydown(key("ArrowDown"));
    expect(search.searchSelected.value).toBe(0);
    search.onSearchKeydown(key("ArrowUp"));
    expect(search.searchSelected.value).toBe(1);
  });

  it("opens the picked hit with Enter and leaves the search", async () => {
    const { search, open } = mountSearch();
    search.openSearch();
    search.searchQuery.value = "sound";
    await nextTick();
    search.onSearchKeydown(key("ArrowDown"));
    search.onSearchKeydown(key("Enter"));
    await nextTick();
    expect(open).toHaveBeenCalledTimes(1);
    expect(open.mock.calls[0][0].title).toBe("Sound effects");
    expect(search.searchActive.value).toBe(false);
    expect(search.searchQuery.value).toBe("");
  });

  it("does nothing on Enter while nothing is listed", async () => {
    const { search, open } = mountSearch();
    search.searchQuery.value = "zzz";
    await nextTick();
    search.onSearchKeydown(key("Enter"));
    expect(open).not.toHaveBeenCalled();
  });

  it("clears the query with Escape, and leaves the search with the next one", async () => {
    const { search } = mountSearch();
    search.openSearch();
    search.searchQuery.value = "sound";
    await nextTick();
    search.onSearchKeydown(key("Escape"));
    expect(search.searchQuery.value).toBe("");
    expect(search.searchActive.value).toBe(true);
    search.onSearchKeydown(key("Escape"));
    expect(search.searchActive.value).toBe(false);
  });
});

describe("useSettingsSearch: the hotkey", () => {
  it("brings the field up with Cmd+F, from anywhere in the window", async () => {
    const { search, wrapper } = mountSearch();
    const event = key("f", { metaKey: true });
    window.dispatchEvent(event);
    expect(event.defaultPrevented).toBe(true);
    expect(search.searchActive.value).toBe(true);
    wrapper.unmount();
  });

  it.each([
    ["without the modifier", { }],
    ["with Shift", { metaKey: true, shiftKey: true }],
    ["with Alt", { metaKey: true, altKey: true }],
    ["with Ctrl instead of Cmd on a Mac", { ctrlKey: true }],
  ])("leaves the key alone %s", (_name, init) => {
    const { search, wrapper } = mountSearch();
    const event = key("f", init);
    window.dispatchEvent(event);
    expect(event.defaultPrevented).toBe(false);
    expect(search.searchActive.value).toBe(false);
    wrapper.unmount();
  });

  it("stops listening once the window is gone", () => {
    const { search, wrapper } = mountSearch();
    wrapper.unmount();
    window.dispatchEvent(key("f", { metaKey: true }));
    expect(search.searchActive.value).toBe(false);
  });
});
