// Settings search: the field's state and keys (type to filter, ↑↓ to pick, Enter to open, Esc to
// clear and then to leave, Cmd/Ctrl+F from anywhere) over an index of what can be found
// (searchIndex.ts). A hit opens through `open`, which goes to the place and lights up the element.
import { computed, nextTick, onBeforeUnmount, onMounted, ref, watch, type ComputedRef } from "vue";
import { isMac } from "../../lib/platform";
import { matchesQuery, type SearchEntry } from "./searchIndex";

/** The most hits listed; a query that matches more is too loose to be worth scrolling. */
export const MAX_SEARCH_RESULTS = 12;

export function useSettingsSearch(deps: {
  entries: ComputedRef<SearchEntry[]>;
  open: (target: SearchEntry, onReady: () => void) => Promise<void>;
}) {
  // The field is always on screen; "active" means it has something typed or has the focus, which
  // is when the results replace the page.
  const searchActive = ref(false);
  const searchQuery = ref("");
  const searchSelected = ref(0);
  const searchInputEl = ref<HTMLInputElement | null>(null);

  function openSearch() {
    searchActive.value = true;
    searchSelected.value = 0;
    void nextTick(() => searchInputEl.value?.focus());
  }

  function closeSearch() {
    searchActive.value = false;
    searchQuery.value = "";
    searchInputEl.value?.blur();
  }

  // Cmd+F (macOS) / Ctrl+F opens search from anywhere in the window.
  function onGlobalSearchHotkey(e: KeyboardEvent) {
    if (!(isMac ? e.metaKey : e.ctrlKey) || e.key.toLowerCase() !== "f") return;
    if (e.altKey || e.shiftKey) return;
    e.preventDefault();
    if (searchActive.value) searchInputEl.value?.focus();
    else openSearch();
  }
  onMounted(() => window.addEventListener("keydown", onGlobalSearchHotkey));
  onBeforeUnmount(() => window.removeEventListener("keydown", onGlobalSearchHotkey));

  const searchResults = computed<SearchEntry[]>(() => {
    if (!searchQuery.value.trim()) return [];
    return deps.entries.value.filter((entry) => matchesQuery(entry, searchQuery.value)).slice(0, MAX_SEARCH_RESULTS);
  });

  async function gotoSearchResult(entry: SearchEntry) {
    // Reveal the destination and remove the results in the same render.
    await deps.open(entry, closeSearch);
  }

  /** ↑↓ move the pick (and keep the field's caret where it is), Enter opens it, Esc clears and then leaves. */
  function onSearchKeydown(e: KeyboardEvent) {
    if (e.key === "Escape") {
      e.preventDefault();
      if (searchQuery.value) searchQuery.value = "";
      else closeSearch();
      return;
    }
    const n = searchResults.value.length;
    if (e.key === "ArrowDown") {
      e.preventDefault();
      if (n > 0) searchSelected.value = (searchSelected.value + 1) % n;
      return;
    }
    if (e.key === "ArrowUp") {
      e.preventDefault();
      if (n > 0) searchSelected.value = (searchSelected.value - 1 + n) % n;
      return;
    }
    if (e.key === "Enter") {
      e.preventDefault();
      const hit = searchResults.value[searchSelected.value];
      if (hit) void gotoSearchResult(hit);
    }
  }

  watch(searchQuery, () => {
    searchSelected.value = 0;
  });
  // Moving the pick with the keys keeps it in view (the list scrolls).
  watch(searchSelected, async () => {
    await nextTick();
    document.querySelector(".sx-hit.selected")?.scrollIntoView({ block: "nearest" });
  });

  return {
    searchActive,
    searchQuery,
    searchSelected,
    searchInputEl,
    openSearch,
    closeSearch,
    onSearchKeydown,
    searchResults,
    gotoSearchResult,
  };
}
