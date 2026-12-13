// Where the settings window is, and how it gets elsewhere. Every way into a page (sidebar, search
// hit, deep link, "fix it" shortcut, the `?tab=` of a new window) assigns to the one `route` here, so
// the limits of the window live in a single place: a place it may not show resolves to the nearest
// one it may, and becomes reachable again if the restriction lifts.
import { computed, nextTick, onBeforeUnmount, ref, watch, type Ref, type WritableComputedRef } from "vue";
import { supportsAgentTasks } from "../../lib/platform";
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
  const requested = ref<SettingsRoute>(initial);
  const limits = computed<NavLimits>(() => ({
    everydayIntegrationsReadOnly: everydayIntegrationsReadOnly.value,
    supportsAgentTasks,
  }));
  const route: WritableComputedRef<SettingsRoute> = computed({
    get: () => limitRoute(requested.value, limits.value),
    set: (next) => {
      requested.value = next;
    },
  });

  function navigate(next: SettingsRoute) {
    route.value = next;
    onNavigate?.();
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

  /**
   * Scroll to an element of the page now showing (the route must already be switched) and light it
   * up briefly. `fallback` is where to go when the element does not exist, e.g. only an integrated
   * Agent has a lifecycle row, so any other Agent falls back to its integration group. `action`
   * (`place#element#action`) is handed to the element's owner once the jump is done.
   */
  async function gotoSettingsTarget(target: string, fallback?: string, action?: string) {
    await nextTick();
    const id = fallback && !document.getElementById(target) ? fallback : target;
    const el = document.getElementById(id);
    if (el) {
      revealSettingsTarget(el);
      await nextTick();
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
    if (settingsTargetTimer) window.clearTimeout(settingsTargetTimer);
  });

  return { route, limits, navigate, jumpElement, settingsTargetHighlight, gotoSettingsTarget };
}

export type SettingsNav = ReturnType<typeof useSettingsRoute>;
