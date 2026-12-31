// The map of the settings window: which pages there are, which of them have sub-pages, and how an
// address (`page`, `page/child`, plus the old five tab names) becomes a place on that map. Pure data
// and rules, so the sidebar, the deep links (`open_settings`, `settings-goto-tab`, the `?tab=` of a new
// window), the search and the overview all agree on one model.
import type { AgentId } from "../../lib/types";
import { parseSettingsTarget } from "./settingsTarget";

export type Page =
  | "overview"
  | "general"
  | "popup"
  | "away"
  | "agents"
  | "remote"
  | "about";

/** A page, or one of its sub-pages (`child` is empty for the page itself). */
export interface SettingsRoute {
  page: Page;
  child: string;
}

export const PAGES: readonly Page[] = [
  "overview",
  "general",
  "popup",
  "away",
  "agents",
  "remote",
  "about",
];

export const OVERVIEW_ROUTE: SettingsRoute = { page: "overview", child: "" };

/** The individual Agents, in the order the sidebar lists them. */
export const AGENT_IDS: readonly AgentId[] = ["cursor", "claude", "codex", "grok", "antigravity", "pi", "dsh"];

/** The IM channels that share one page layout, in the order the sidebar lists them. */
export const IM_CHANNEL_IDS = ["feishu", "telegram", "dingding", "slack"] as const;
export type ImChannelId = (typeof IM_CHANNEL_IDS)[number];

/** What a window may show. The Dev Instance has no Agents page; Agent tasks need a supported terminal. */
export interface NavLimits {
  everydayIntegrationsReadOnly: boolean;
  supportsAgentTasks: boolean;
  supportsTodoSync?: boolean;
}

export const DEFAULT_LIMITS: NavLimits = {
  everydayIntegrationsReadOnly: false,
  supportsAgentTasks: true,
  supportsTodoSync: true,
};

/** The sidebar's groups: the heading's i18n key under `settings.ui.nav` (none for the first). */
export const NAV_SECTIONS: readonly { id: string; heading: string | null; pages: readonly Page[] }[] = [
  { id: "top", heading: null, pages: ["overview"] },
  { id: "local", heading: "local", pages: ["general", "popup", "away"] },
  { id: "connect", heading: "connect", pages: ["agents", "remote"] },
  { id: "system", heading: "system", pages: ["about"] },
];

/** Sub-pages listed in the sidebar. General opens its sync sub-pages from rows only. */
export function childrenOf(page: Page, limits: NavLimits = DEFAULT_LIMITS): readonly string[] {
  if (page === "agents") return limits.everydayIntegrationsReadOnly ? [] : ["behavior", ...AGENT_IDS];
  if (page === "remote") {
    return ["ios", ...IM_CHANNEL_IDS, ...(limits.supportsAgentTasks ? ["tasks"] : [])];
  }
  return [];
}

export function isPage(value: string): value is Page {
  return (PAGES as readonly string[]).includes(value);
}

/** Whether the window may show this place at all. */
export function isValidRoute(route: SettingsRoute, limits: NavLimits = DEFAULT_LIMITS): boolean {
  if (!isPage(route.page)) return false;
  if (route.page === "agents" && limits.everydayIntegrationsReadOnly) return false;
  if (route.child === "") return true;
  if (route.page === "general") {
    if (route.child === "preference-sync") return true;
    if (route.child === "todo-sync") {
      return limits.supportsTodoSync !== false && !limits.everydayIntegrationsReadOnly;
    }
    return false;
  }
  return childrenOf(route.page, limits).includes(route.child);
}

/**
 * The place the window really shows for a requested one: a place it may not show resolves to the
 * nearest one it may (a sub-page it lacks to its page, an Agents page it must not have to the
 * overview), and becomes reachable again if the restriction lifts.
 */
export function limitRoute(route: SettingsRoute, limits: NavLimits = DEFAULT_LIMITS): SettingsRoute {
  if (!isPage(route.page)) return OVERVIEW_ROUTE;
  if (route.page === "agents" && limits.everydayIntegrationsReadOnly) return OVERVIEW_ROUTE;
  if (!isValidRoute(route, limits)) {
    return { page: route.page, child: "" };
  }
  return route;
}

export function routeEquals(a: SettingsRoute, b: SettingsRoute): boolean {
  return a.page === b.page && a.child === b.child;
}

/** `page` or `page/child`: the place half of an address (see `resolveSettingsTarget`). */
export function routeAddress(route: SettingsRoute): string {
  return route.child ? `${route.page}/${route.child}` : route.page;
}

/** The page a sub-page belongs to; null for a page itself. */
export function parentOf(route: SettingsRoute): SettingsRoute | null {
  return route.child ? { page: route.page, child: "" } : null;
}

export interface ResolvedTarget {
  route: SettingsRoute;
  /** Empty when the address only names a place. */
  element: string;
  /** Empty when the address only points at the element. */
  action: string;
}

/** Old tabs and settings that moved to a different page. */
function legacyRoute(tab: string, element: string): SettingsRoute | null {
  const shared = element === "collaboration-default" || element.startsWith("session-title");
  if (
    (shared && (tab === "agents" || tab === "integration")) ||
    (element === "agent-notes" && (tab === "agents" || tab === "labs" || tab === "experimental"))
  ) {
    return { page: "agents", child: "behavior" };
  }
  switch (tab) {
    case "general":
      if (element === "quick-replies") return { page: "popup", child: "" };
      if (element === "manual-update") return { page: "about", child: "" };
      if (element === "away-card") return { page: "away", child: "" };
      return { page: "general", child: "" };
    case "integration": {
      const agent = AGENT_IDS.find((id) => element.endsWith(`-${id}`));
      return { page: "agents", child: agent ?? "" };
    }
    case "channel": {
      if (element === "popup") return { page: "popup", child: "" };
      if (element === "channel-ios") return { page: "remote", child: "ios" };
      const channel = IM_CHANNEL_IDS.find((id) => element === `channel-${id}`);
      return { page: "remote", child: channel ?? "" };
    }
    case "advanced":
      return { page: "remote", child: "tasks" };
    case "labs":
    case "experimental":
      if (element === "persistent-inbox") return { page: "popup", child: "" };
      if (element.startsWith("agent-collaboration")) return { page: "agents", child: "behavior" };
      if (element === "todo-sync-card" || element.startsWith("todo-sync")) {
        return { page: "general", child: "todo-sync" };
      }
      return { page: "general", child: "" };
    default:
      return null;
  }
}

/**
 * Turn an address into a place on the map: `page[/child][#element[#action]]`, or the old
 * `tab[#element[#action]]` (general, integration, channel, advanced, experimental, labs), which keeps
 * working for the callers and users that still hold such an address. Null for an address that names
 * nothing the window has (the caller then leaves the window where it is). The limits are not applied
 * here: `limitRoute` does that when the place is shown.
 */
export function resolveSettingsTarget(raw: string): ResolvedTarget | null {
  const { place, element, action } = parseSettingsTarget(raw);
  const [pageName = "", child = ""] = place.split("/");
  if (child === "") {
    const moved = legacyRoute(pageName, element);
    if (moved) return { route: moved, element, action };
  }
  if (!isPage(pageName)) return null;
  const route = { page: pageName, child };
  return isValidRoute(route) ? { route, element, action } : null;
}
