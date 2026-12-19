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
  | "labs"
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
  "labs",
  "about",
];

export const OVERVIEW_ROUTE: SettingsRoute = { page: "overview", child: "" };

/** The Agents sub-pages, in the order the sidebar lists them. */
export const AGENT_IDS: readonly AgentId[] = ["cursor", "claude", "codex", "grok", "antigravity", "pi", "dsh"];

/** The IM channels that share one page layout, in the order the sidebar lists them. */
export const IM_CHANNEL_IDS = ["feishu", "telegram", "dingding", "slack"] as const;
export type ImChannelId = (typeof IM_CHANNEL_IDS)[number];

/** What a window may show. The Dev Instance has no Agents page; Agent tasks need a supported terminal. */
export interface NavLimits {
  everydayIntegrationsReadOnly: boolean;
  supportsAgentTasks: boolean;
}

export const DEFAULT_LIMITS: NavLimits = { everydayIntegrationsReadOnly: false, supportsAgentTasks: true };

/** The sidebar's groups: the heading's i18n key under `settings.ui.nav` (none for the first). */
export const NAV_SECTIONS: readonly { id: string; heading: string | null; pages: readonly Page[] }[] = [
  { id: "top", heading: null, pages: ["overview"] },
  { id: "local", heading: "local", pages: ["general", "popup", "away"] },
  { id: "connect", heading: "connect", pages: ["agents", "remote"] },
  { id: "system", heading: "system", pages: ["labs", "about"] },
];

/** Sub-pages listed in the sidebar. General opens preference sync from a single row only. */
export function childrenOf(page: Page, limits: NavLimits = DEFAULT_LIMITS): readonly string[] {
  if (page === "agents") return limits.everydayIntegrationsReadOnly ? [] : AGENT_IDS;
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
  if (route.page === "general") return route.child === "preference-sync";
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

/** The legacy tab an old address named, mapped to where its content lives now. */
function legacyRoute(tab: string, element: string): SettingsRoute | null {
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
    case "experimental":
      return { page: "labs", child: "" };
    default:
      return null;
  }
}

/**
 * Turn an address into a place on the map: `page[/child][#element[#action]]`, or the old
 * `tab[#element[#action]]` (general, integration, channel, advanced, experimental), which keeps
 * working for the callers and users that still hold such an address. Null for an address that names
 * nothing the window has (the caller then leaves the window where it is). The limits are not applied
 * here: `limitRoute` does that when the place is shown.
 */
export function resolveSettingsTarget(raw: string): ResolvedTarget | null {
  const { place, element, action } = parseSettingsTarget(raw);
  if ((place === "labs" || place === "experimental") && element === "persistent-inbox") {
    return { route: { page: "popup", child: "" }, element, action };
  }
  const [pageName = "", child = ""] = place.split("/");
  if (isPage(pageName)) {
    // A sub-page the page does not have is a typo, not a place: keep the page only when no child was named.
    if (!isValidRoute({ page: pageName, child })) return null;
    // "general" is both the earlier General tab and today's page: an element that moved out of the tab
    // goes where it lives now, and any other stays on the page.
    if (child === "" && pageName === "general") {
      const moved = legacyRoute(pageName, element);
      if (moved && moved.page !== "general") return { route: moved, element, action };
    }
    return { route: { page: pageName, child }, element, action };
  }
  if (child !== "") return null;
  const route = legacyRoute(pageName, element);
  return route ? { route, element, action } : null;
}
