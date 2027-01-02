// Where the settings window is, and how it gets elsewhere. Every way into a page (sidebar, search
// hit, deep link, "fix it" shortcut, the `?tab=` of a new window) assigns to the one `route` here, so
// the limits of the window live in a single place: a place it may not show resolves to the nearest
// one it may, and becomes reachable again if the restriction lifts.
import { computed, nextTick, onBeforeUnmount, ref, shallowRef, watch, type Ref, type WritableComputedRef } from "vue";
import { isMac, supportsAgentTasks } from "../../lib/platform";
import {
  limitRoute,
  OVERVIEW_ROUTE,
  resolveSettingsTarget,
  routeAddress,
  type NavLimits,
  type SettingsRoute,
} from "./nav";
import { actOnSettingsTarget, revealSettingsTarget } from "./targetAction";

/** The place a new window opens at: the `?tab=` of its URL (an address), or the overview. */
export function initialRoute(search: string = window.location.search): SettingsRoute {
  const raw = new URLSearchParams(search).get("tab") ?? "";
  return resolveSettingsTarget(raw)?.route ?? OVERVIEW_ROUTE;
}

export function useSettingsRoute(
  everydayIntegrationsReadOnly: Ref<boolean>,
  initial: SettingsRoute = initialRoute(),
  onNavigate?: () => void,
) {
  // A second click on the same page supersedes an outstanding jump too.
  const requested = shallowRef({ route: initial, generation: 0 });
  const navigation = computed(() => requested.value.generation);
  let reveal: (() => void) | undefined;
  const limits = computed<NavLimits>(() => ({
    everydayIntegrationsReadOnly: everydayIntegrationsReadOnly.value,
    supportsAgentTasks,
    supportsTodoSync: isMac && !everydayIntegrationsReadOnly.value,
  }));
  const route: WritableComputedRef<SettingsRoute> = computed({
    get: () => limitRoute(requested.value.route, limits.value),
    set: (next) => {
      requested.value = { route: next, generation: navigation.value + 1 };
    },
  });

  function navigate(next: SettingsRoute, onReady?: () => void) {
    reveal = () => { onReady?.(); onNavigate?.(); };
    route.value = next;
    return navigation.value;
  }

  function pageLoaded() {
    const ready = reveal;
    reveal = undefined;
    ready?.();
  }

  /**
   * The element a jump asked for, kept while the window stays on that place. A page that hides
   * something by default (the Labs list while the master switch is off) shows what a jump is about
   * to light up, as the old Experimental tab did for the todo window's "enable iCloud sync" link.
   */
  const jumpElement = ref("");
  watch(
    () => routeAddress(route.value),
    () => {
      jumpElement.value = "";
    },
    { flush: "sync" },
  );

  /** The element a jump is lighting up; the groups and rows that carry its id highlight themselves. */
  const settingsTargetHighlight = ref("");
  let settingsTargetTimer: number | undefined;

  // A dynamic import can finish before Vue has mounted its component. The window
  // signals the real page's mount, and releases any jump superseded by a new page.
  let pageReady: Promise<boolean> | undefined;
  let finishMount: ((mounted: boolean) => void) | undefined;
  function beginPageMount() {
    finishMount?.(false);
    pageReady = new Promise<boolean>(resolve => { finishMount = resolve; });
  }
  function pageLoadFailed() {
    reveal = undefined;
    finishMount?.(false);
  }
  function pageMounted(address: string) {
    if (address === routeAddress(route.value)) finishMount?.(true);
  }

  /**
   * Scroll to an element of the page now showing (the route must already be switched) and light it
   * up briefly. `fallback` is where to go when the element does not exist, e.g. only an integrated
   * Agent has a lifecycle row, so any other Agent falls back to its integration group. `action`
   * (`place#element#action`) is handed to the element's owner once the jump is done.
   */
  async function gotoSettingsTarget(target: string, fallback?: string, action?: string, generation = navigation.value) {
    if (generation !== navigation.value) return;
    const mount = pageReady;
    if (mount && !(await mount)) return;
    if (!target) return;
    await nextTick();
    if (generation !== navigation.value || mount !== pageReady) return;
    const id = fallback && !document.getElementById(target) ? fallback : target;
    const el = document.getElementById(id);
    if (el) {
      revealSettingsTarget(el);
      await nextTick();
      if (generation !== navigation.value || mount !== pageReady) return;
    }
    settingsTargetHighlight.value = id;
    el?.scrollIntoView({ behavior: "smooth", block: "center" });
    if (settingsTargetTimer) window.clearTimeout(settingsTargetTimer);
    settingsTargetTimer = window.setTimeout(() => {
      settingsTargetHighlight.value = "";
      settingsTargetTimer = undefined;
    }, 2200);
    if (action) actOnSettingsTarget(el, action);
  }

  onBeforeUnmount(() => {
    pageLoadFailed();
    pageReady = Promise.resolve(false);
    if (settingsTargetTimer) window.clearTimeout(settingsTargetTimer);
  });

  return { route, limits, navigate, navigation, jumpElement, settingsTargetHighlight, gotoSettingsTarget,
    beginPageMount, pageLoaded, pageMounted, pageLoadFailed };
}

export type SettingsNav = ReturnType<typeof useSettingsRoute>;
